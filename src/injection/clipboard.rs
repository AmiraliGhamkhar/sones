//! Controlled clipboard fallback (requirements 11–14).
//!
//! Policy (pure, tested everywhere):
//! * [`decide_fallback`] — before touching the clipboard, every existing
//!   format must be preservable ([`FormatCapability::PreservedAsMemory`]);
//!   if any format cannot be read and copied safely (owner-rendered,
//!   bitmap/metafile/picture, delayed rendering) the fallback is refused
//!   (requirement 13). If the clipboard sequence number changed since the
//!   snapshot, the fallback is refused so newer user content is never
//!   overwritten (requirement 14).
//! * [`decide_restore`] — after our paste we restore the snapshot, but only
//!   while the clipboard still carries the sequence our write produced; if
//!   the user copied something newer in the meantime, restoring is skipped
//!   (requirement 14) and the change is reported.
//!
//! The Win32 adapter (`win32`, Windows only) snapshots sequence + formats
//! (copying format bytes out of global memory), writes `CF_UNICODETEXT`
//! under the same sequence guard, and restores the snapshot.

use crate::injection::RefuseReason;

/// `CF_UNICODETEXT` clipboard format id.
pub const CF_UNICODETEXT: u32 = 13;

/// Whether one existing clipboard format can be preserved across our write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatCapability {
    /// Bytes were read out of global memory and can be re-offered later.
    PreservedAsMemory,
    /// The format cannot be safely read/copied (owner-rendered, non-memory
    /// handle, delayed rendering): the fallback must refuse.
    CannotPreserve,
}

/// One clipboard format with its preservation capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFormatEntry {
    /// Win32 clipboard format id.
    pub format: u32,
    /// Preservation capability decided at snapshot time.
    pub capability: FormatCapability,
}

/// Snapshot of the clipboard taken before any fallback write
/// (requirements 12, 13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    /// `GetClipboardSequenceNumber` at snapshot time.
    pub sequence: u32,
    /// Every format present at snapshot time with its capability.
    pub formats: Vec<ClipboardFormatEntry>,
    /// Existing text content (`CF_UNICODETEXT`), if any.
    pub text: Option<String>,
    /// Raw bytes copied out of global memory for every format marked
    /// [`FormatCapability::PreservedAsMemory`]; restoration replays these.
    pub preserved_data: Vec<(u32, Vec<u8>)>,
}

/// Decide whether the controlled fallback may replace the clipboard
/// (requirements 13, 14).
pub fn decide_fallback(
    snapshot: &ClipboardSnapshot,
    sequence_now: u32,
) -> Result<(), RefuseReason> {
    let foreign: Vec<u32> = snapshot
        .formats
        .iter()
        .filter(|f| f.capability == FormatCapability::CannotPreserve)
        .map(|f| f.format)
        .collect();
    if !foreign.is_empty() {
        return Err(RefuseReason::ForeignClipboardFormats { formats: foreign });
    }
    if sequence_now != snapshot.sequence {
        return Err(RefuseReason::ClipboardChangedSinceCapture);
    }
    Ok(())
}

/// Whether to restore the snapshot after our paste (requirement 14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreAction {
    /// The clipboard still holds our write: restore the snapshot.
    Restore,
    /// Newer user content arrived after our write: leave it alone.
    Skip,
}

/// Decide on restoration: `sequence_after_our_write` is the sequence number
/// right after our controlled write; `sequence_now` is the current one.
///
/// If they differ, somebody else wrote the clipboard after us (typically the
/// user copying something during the paste) — restoring would clobber their
/// content, so we skip (and report [`RestoreAction::Skip`]).
pub fn decide_restore(sequence_after_our_write: u32, sequence_now: u32) -> RestoreAction {
    if sequence_now == sequence_after_our_write {
        RestoreAction::Restore
    } else {
        RestoreAction::Skip
    }
}

/// Win32 clipboard adapter (Windows only): snapshots with format
/// capability probes, sequence-guarded `CF_UNICODETEXT` writes and
/// snapshot restoration.
#[cfg(windows)]
pub mod win32 {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };

    use super::{
        CF_UNICODETEXT, ClipboardFormatEntry, ClipboardSnapshot, FormatCapability, decide_fallback,
    };
    use crate::injection::RefuseReason;

    /// Read the clipboard sequence number.
    pub fn sequence() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    fn copy_out(handle: HANDLE) -> Option<Vec<u8>> {
        let size = unsafe { GlobalSize(HGLOBAL(handle.0)) };
        if size == 0 {
            return None;
        }
        let ptr = unsafe { GlobalLock(HGLOBAL(handle.0)) };
        if ptr.is_null() {
            return None;
        }
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
        unsafe {
            let _ = GlobalUnlock(HGLOBAL(handle.0));
        }
        Some(bytes)
    }

    /// Take the controlled snapshot: sequence number, every format with a
    /// preservation decision, and the current text (requirements 12, 13).
    ///
    /// Formats whose handles are not movable global memory (or that cannot
    /// be read at all — delayed rendering) are marked `CannotPreserve`.
    pub fn snapshot() -> Result<ClipboardSnapshot, RefuseReason> {
        let sequence = sequence();
        let mut formats = Vec::new();
        let mut text = None;
        let mut preserved_data = Vec::new();
        unsafe { OpenClipboard(None) }.map_err(|e| RefuseReason::ClipboardUnavailable {
            detail: e.to_string(),
        })?;
        let mut format = 0u32;
        loop {
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            let mut capability = FormatCapability::CannotPreserve;
            if let Ok(handle) = unsafe { GetClipboardData(format) } {
                if handle.0.is_null() {
                    // Delayed rendering: we cannot copy the bytes out now.
                } else if let Some(bytes) = copy_out(handle) {
                    capability = FormatCapability::PreservedAsMemory;
                    if format == CF_UNICODETEXT {
                        let units: Vec<u16> = bytes
                            .chunks_exact(2)
                            .map(|b| u16::from_le_bytes([b[0], b[1]]))
                            .take_while(|u| *u != 0)
                            .collect();
                        text = Some(String::from_utf16_lossy(&units));
                    }
                    preserved_data.push((format, bytes));
                }
            }
            formats.push(ClipboardFormatEntry { format, capability });
        }
        let _ = unsafe { CloseClipboard() };
        Ok(ClipboardSnapshot {
            sequence,
            formats,
            text,
            preserved_data,
        })
    }

    /// Controlled write of `text` as `CF_UNICODETEXT` (requirement 11).
    ///
    /// The sequence number is re-checked immediately before `EmptyClipboard`
    /// (requirement 14) — if the clipboard changed since `snapshot`, nothing
    /// is touched and [`RefuseReason::ClipboardChangedSinceCapture`] is
    /// returned. On success the sequence number after our write is returned
    /// for [`decide_restore`].
    pub fn write_text(snapshot: &ClipboardSnapshot, text: &str) -> Result<u32, RefuseReason> {
        unsafe { OpenClipboard(None) }.map_err(|e| RefuseReason::ClipboardUnavailable {
            detail: e.to_string(),
        })?;
        let seq_now = sequence();
        if seq_now != snapshot.sequence {
            let _ = unsafe { CloseClipboard() };
            return Err(RefuseReason::ClipboardChangedSinceCapture);
        }
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        let bytes =
            unsafe { core::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2) };
        let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(|e| {
            RefuseReason::ClipboardWriteFailed {
                detail: e.to_string(),
            }
        })?;
        let ptr = unsafe { GlobalLock(mem) };
        if ptr.is_null() {
            unsafe {
                let _ = GlobalFree(Some(mem));
            }
            let _ = unsafe { CloseClipboard() };
            return Err(RefuseReason::ClipboardWriteFailed {
                detail: "GlobalLock failed".into(),
            });
        }
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(mem);
        }
        if let Err(e) = unsafe { EmptyClipboard() } {
            unsafe {
                let _ = GlobalFree(Some(mem));
            }
            let _ = unsafe { CloseClipboard() };
            return Err(RefuseReason::ClipboardWriteFailed {
                detail: e.to_string(),
            });
        }
        // Ownership of `mem` moves to the system on success.
        let placed = unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))) };
        let _ = unsafe { CloseClipboard() };
        placed.map_err(|e| RefuseReason::ClipboardWriteFailed {
            detail: e.to_string(),
        })?;
        Ok(sequence())
    }

    /// Restore a previously preserved snapshot (requirement 12).
    ///
    /// Callers must gate this with [`decide_restore`]; the write itself
    /// re-checks the sequence once more so a user copy between the decision
    /// and the restore is still protected. The snapshot's preserved bytes
    /// are replayed verbatim (`CF_UNICODETEXT` included).
    pub fn restore(
        snapshot: &ClipboardSnapshot,
        sequence_after_our_write: u32,
    ) -> Result<(), RefuseReason> {
        unsafe { OpenClipboard(None) }.map_err(|e| RefuseReason::ClipboardUnavailable {
            detail: e.to_string(),
        })?;
        let seq_now = sequence();
        if seq_now != sequence_after_our_write {
            let _ = unsafe { CloseClipboard() };
            return Err(RefuseReason::ClipboardChangedSinceCapture);
        }
        if let Err(e) = unsafe { EmptyClipboard() } {
            let _ = unsafe { CloseClipboard() };
            return Err(RefuseReason::ClipboardWriteFailed {
                detail: e.to_string(),
            });
        }
        for (format, bytes) in &snapshot.preserved_data {
            let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(|e| {
                RefuseReason::ClipboardWriteFailed {
                    detail: e.to_string(),
                }
            })?;
            let ptr = unsafe { GlobalLock(mem) };
            if ptr.is_null() {
                unsafe {
                    let _ = GlobalFree(Some(mem));
                }
                let _ = unsafe { CloseClipboard() };
                return Err(RefuseReason::ClipboardWriteFailed {
                    detail: "GlobalLock failed".into(),
                });
            }
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
                let _ = GlobalUnlock(mem);
            }
            let placed = unsafe { SetClipboardData(*format, Some(HANDLE(mem.0))) };
            if let Err(e) = placed {
                unsafe {
                    let _ = GlobalFree(Some(mem));
                }
                let _ = unsafe { CloseClipboard() };
                return Err(RefuseReason::ClipboardWriteFailed {
                    detail: e.to_string(),
                });
            }
        }
        let _ = unsafe { CloseClipboard() };
        Ok(())
    }

    /// Guarded write used by the injector: policy check + controlled write.
    pub fn controlled_write(snapshot: &ClipboardSnapshot, text: &str) -> Result<u32, RefuseReason> {
        decide_fallback(snapshot, sequence())?;
        write_text(snapshot, text)
    }
}
