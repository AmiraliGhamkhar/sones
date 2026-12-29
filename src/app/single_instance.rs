//! Per-user single-instance guard.
//!
//! Windows uses a named mutex in the interactive session namespace. Other
//! platforms use an exclusive create-once lock file as a development aid.

/// Holds the OS primitive for the lifetime of the application.
pub struct SingleInstance {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
    #[cfg(not(windows))]
    lock_path: std::path::PathBuf,
}

impl SingleInstance {
    /// Acquire the process-wide per-user guard.
    ///
    /// `Ok(None)` means another process already owns the application slot.
    pub fn acquire() -> std::io::Result<Option<Self>> {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
            use windows::Win32::System::Threading::CreateMutexW;
            use windows::core::PCWSTR;

            let name: Vec<u16> = "Local\\Sones.Dictation.Singleton\0"
                .encode_utf16()
                .collect();
            // SAFETY: `name` is a NUL-terminated UTF-16 buffer that outlives the call; no security attributes.
            let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
                .map_err(|err| std::io::Error::other(format!("CreateMutexW failed: {err}")))?;
            // SAFETY: reads this thread's last-error value; no preconditions.
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                // SAFETY: the handle was opened by this code, is owned here and closed exactly once.
                let _ = unsafe { CloseHandle(handle) };
                return Ok(None);
            }
            Ok(Some(Self { handle }))
        }
        #[cfg(not(windows))]
        {
            let lock_path = std::env::temp_dir().join(format!(
                "sones-{}.lock",
                std::env::var("USER")
                    .or_else(|_| std::env::var("USERNAME"))
                    .unwrap_or_else(|_| "user".into())
            ));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(_) => Ok(Some(Self { lock_path })),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
                Err(err) => Err(err),
            }
        }
    }
}

#[cfg(windows)]
impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this code, is owned here and closed exactly once.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

#[cfg(not(windows))]
impl Drop for SingleInstance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}
