//! At-rest protection for locally stored recovery text.
//!
//! On Windows, data is sealed with DPAPI (`CryptProtectData`, current-user
//! scope, no UI, app-specific entropy). Only the same Windows user on the
//! same machine can open it, and a copy of the file alone is unreadable.
//!
//! Other platforms have no product build. There the payload is stored
//! unsealed (scheme 0) with owner-only file permissions, so tests and
//! developer tools keep working; [`PROTECTED_AT_REST`] reports which mode
//! is active.
//!
//! Plaintext buffers that pass through this module are wiped with
//! [`wipe`] before release.

use std::io;

/// File magic for the sealed recovery format.
pub const MAGIC: &[u8; 8] = b"SONESRC1";
/// Payload stored unsealed (non-Windows development builds only).
pub const SCHEME_PLAIN: u8 = 0;
/// Payload sealed with Windows DPAPI (current user).
pub const SCHEME_DPAPI: u8 = 1;

/// Whether this build seals data at rest.
pub const PROTECTED_AT_REST: bool = cfg!(windows);

/// Overwrite a buffer with zeros in a way the optimizer must keep.
pub fn wipe(buf: &mut [u8]) {
    for byte in buf.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Seal `plain` into the on-disk envelope `MAGIC | scheme | payload`.
pub fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
    let (scheme, payload) = platform::seal(plain)?;
    let mut out = Vec::with_capacity(MAGIC.len() + 1 + payload.len());
    out.extend_from_slice(MAGIC);
    out.push(scheme);
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Open an envelope produced by [`seal`]. The caller should [`wipe`] the
/// returned plaintext when done with it.
pub fn open(envelope: &[u8]) -> io::Result<Vec<u8>> {
    let header = MAGIC.len() + 1;
    if envelope.len() < header || &envelope[..MAGIC.len()] != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "recovery file has an unknown format",
        ));
    }
    let payload = &envelope[header..];
    match envelope[MAGIC.len()] {
        SCHEME_DPAPI => platform::open_dpapi(payload),
        SCHEME_PLAIN if !PROTECTED_AT_REST => Ok(payload.to_vec()),
        SCHEME_PLAIN => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unprotected recovery file refused on a protected build",
        )),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "recovery file uses an unknown protection scheme",
        )),
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::io;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
    /// App-specific secondary entropy: another program running as the same
    /// user cannot open the blob with a plain `CryptUnprotectData` call.
    const ENTROPY: &[u8] = b"sones/recovery/v1";

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            description: *const u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            data_in: *const DataBlob,
            description: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    fn blob(bytes: &[u8]) -> io::Result<DataBlob> {
        Ok(DataBlob {
            cb_data: u32::try_from(bytes.len())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "data too large"))?,
            pb_data: bytes.as_ptr().cast_mut(),
        })
    }

    /// Copy a DPAPI-allocated output blob, optionally wipe it, and free it.
    fn take(out: DataBlob, wipe_source: bool) -> Vec<u8> {
        if out.pb_data.is_null() {
            return Vec::new();
        }
        // SAFETY: DPAPI returned `cb_data` bytes at `pb_data`.
        let slice = unsafe { std::slice::from_raw_parts_mut(out.pb_data, out.cb_data as usize) };
        let copy = slice.to_vec();
        if wipe_source {
            super::wipe(slice);
        }
        // SAFETY: the buffer was allocated by DPAPI with LocalAlloc.
        unsafe { LocalFree(out.pb_data.cast()) };
        copy
    }

    pub(super) fn seal(plain: &[u8]) -> io::Result<(u8, Vec<u8>)> {
        let input = blob(plain)?;
        let entropy = blob(ENTROPY)?;
        let mut out = DataBlob {
            cb_data: 0,
            pb_data: std::ptr::null_mut(),
        };
        // SAFETY: all pointers are valid for the duration of the call.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::other(format!(
                "CryptProtectData failed: {}",
                io::Error::last_os_error()
            )));
        }
        Ok((super::SCHEME_DPAPI, take(out, false)))
    }

    pub(super) fn open_dpapi(sealed: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(sealed)?;
        let entropy = blob(ENTROPY)?;
        let mut out = DataBlob {
            cb_data: 0,
            pb_data: std::ptr::null_mut(),
        };
        // SAFETY: all pointers are valid for the duration of the call.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "recovery file cannot be opened by this Windows user: {}",
                    io::Error::last_os_error()
                ),
            ));
        }
        Ok(take(out, true))
    }
}

#[cfg(not(windows))]
mod platform {
    use std::io;

    pub(super) fn seal(plain: &[u8]) -> io::Result<(u8, Vec<u8>)> {
        Ok((super::SCHEME_PLAIN, plain.to_vec()))
    }

    pub(super) fn open_dpapi(_sealed: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "DPAPI-sealed recovery files can only be opened on Windows",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_envelope_checks() {
        let text = "متن آزمایشی synthetic 120/80".as_bytes();
        let sealed = seal(text).unwrap();
        assert_eq!(&sealed[..8], MAGIC);
        if PROTECTED_AT_REST {
            assert_eq!(sealed[8], SCHEME_DPAPI);
            assert!(
                !sealed.windows(text.len()).any(|w| w == text),
                "plaintext must not appear in the sealed file"
            );
        }
        let mut opened = open(&sealed).unwrap();
        assert_eq!(opened, text);
        wipe(&mut opened);
        assert!(opened.iter().all(|&b| b == 0));

        assert!(open(b"short").is_err());
        assert!(open(b"NOTMAGIC\x01abc").is_err());
        let mut unknown = MAGIC.to_vec();
        unknown.push(9);
        assert!(open(&unknown).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn tampered_dpapi_blob_is_rejected() {
        let mut sealed = seal(b"synthetic").unwrap();
        let last = sealed.len() - 1;
        sealed[last] ^= 0xFF;
        assert!(open(&sealed).is_err());
        let mut plain = MAGIC.to_vec();
        plain.push(SCHEME_PLAIN);
        plain.extend_from_slice(b"x");
        assert!(
            open(&plain).is_err(),
            "unsealed files are refused on Windows"
        );
    }
}
