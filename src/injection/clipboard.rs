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

/// Upper bound on clipboard bytes copied into one snapshot. A clipboard
/// holding more than this (for example a large copied file's contents) is
/// not copied into memory: the affected format is marked
/// [`FormatCapability::CannotPreserve`], so the clipboard fallback is
/// refused and the user's clipboard is left untouched.
pub const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

/// Whether a format of `size` bytes still fits the snapshot budget after
/// `used` bytes were already copied.
pub fn fits_snapshot_budget(used: usize, size: usize) -> bool {
    used.checked_add(size)
        .is_some_and(|total| total <= MAX_SNAPSHOT_BYTES)
}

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
    let mut foreign: Vec<u32> = snapshot
        .formats
        .iter()
        .filter(|f| f.capability == FormatCapability::CannotPreserve)
        .map(|f| f.format)
        .collect();
    // Do not trust a caller-supplied "preservable" flag unless the copied
    // bytes are actually present, unique, and correspond exactly to formats
    // in the snapshot. Otherwise restoration could silently omit clipboard
    // data (or synthesize a format that was not originally present).
    for format in snapshot
        .formats
        .iter()
        .filter(|f| f.capability == FormatCapability::PreservedAsMemory)
        .map(|f| f.format)
    {
        if snapshot
            .preserved_data
            .iter()
            .filter(|(saved, _)| *saved == format)
            .count()
            != 1
        {
            foreign.push(format);
        }
    }
    for (format, _) in &snapshot.preserved_data {
        if snapshot
            .formats
            .iter()
            .filter(|entry| entry.format == *format)
            .count()
            != 1
        {
            foreign.push(*format);
        }
    }
    foreign.sort_unstable();
    foreign.dedup();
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
    /// Restoration was attempted but the OS rejected it; the error is also
    /// retained on [`crate::injection::CommitReport`].
    Failed,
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
    use std::cell::RefCell;

    use windows::Win32::Foundation::{
        GetLastError, GlobalFree, HANDLE, HGLOBAL, HINSTANCE, SetLastError, WIN32_ERROR,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
        GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use super::{
        CF_UNICODETEXT, ClipboardFormatEntry, ClipboardSnapshot, FormatCapability, decide_fallback,
    };
    use crate::injection::RefuseReason;

    struct ClipboardOwner(windows::Win32::Foundation::HWND);

    impl Drop for ClipboardOwner {
        fn drop(&mut self) {
            // SAFETY: the window was created by this code on this thread and is destroyed once.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    thread_local! {
        /// OpenClipboard needs a real owner HWND: passing NULL makes
        /// EmptyClipboard clear ownership and can cause SetClipboardData to
        /// fail. Keep one hidden, non-activating owner per calling thread.
        static CLIPBOARD_OWNER: RefCell<Option<ClipboardOwner>> =
            const { RefCell::new(None) };
    }

    fn clipboard_owner() -> Result<windows::Win32::Foundation::HWND, RefuseReason> {
        CLIPBOARD_OWNER.with(|slot| {
            if let Some(owner) = slot.borrow().as_ref() {
                return Ok(owner.0);
            }
            // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
            let instance = unsafe { GetModuleHandleW(None) }.map_err(|e| {
                RefuseReason::ClipboardUnavailable {
                    detail: format!("GetModuleHandleW failed: {e}"),
                }
            })?;
            const CLASS: [u16; 7] = [
                b'S' as u16,
                b'T' as u16,
                b'A' as u16,
                b'T' as u16,
                b'I' as u16,
                b'C' as u16,
                0,
            ];
            const TITLE: [u16; 1] = [0];
            // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class was registered by this module; no create parameter is passed.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    windows::core::PCWSTR(CLASS.as_ptr()),
                    windows::core::PCWSTR(TITLE.as_ptr()),
                    WINDOW_STYLE(WS_POPUP.0),
                    -32000,
                    -32000,
                    1,
                    1,
                    None,
                    None,
                    Some(HINSTANCE(instance.0)),
                    None,
                )
            }
            .map_err(|e| RefuseReason::ClipboardUnavailable {
                detail: format!("creating clipboard owner window failed: {e}"),
            })?;
            *slot.borrow_mut() = Some(ClipboardOwner(hwnd));
            Ok(hwnd)
        })
    }

    /// RAII ownership for an opened Win32 clipboard. Every early return
    /// closes the clipboard before the caller can retry or surface an error.
    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open() -> Result<Self, RefuseReason> {
            let owner = clipboard_owner()?;
            // SAFETY: `owner` is our live message-only window; the guard closes the clipboard on drop.
            unsafe { OpenClipboard(Some(owner)) }.map_err(|e| {
                RefuseReason::ClipboardUnavailable {
                    detail: e.to_string(),
                }
            })?;
            Ok(Self)
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: only reached from the guard that successfully opened the clipboard.
            let _ = unsafe { CloseClipboard() };
        }
    }

    /// A movable global-memory block that is freed unless ownership is
    /// successfully transferred to the system clipboard.
    struct GlobalBlock(HGLOBAL);

    impl GlobalBlock {
        fn from_bytes(bytes: &[u8]) -> Result<Self, RefuseReason> {
            // SAFETY: allocates a fresh movable block; ownership stays with the returned guard.
            let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(|e| {
                RefuseReason::ClipboardWriteFailed {
                    detail: format!("GlobalAlloc failed: {e}"),
                }
            })?;
            // SAFETY: `handle` is a live global memory block (ours, or the clipboard's while it is open); the lock is released below.
            let ptr = unsafe { GlobalLock(handle) };
            if ptr.is_null() {
                // SAFETY: the block is ours (never handed to the clipboard) and is freed once.
                unsafe {
                    let _ = GlobalFree(Some(handle));
                }
                return Err(RefuseReason::ClipboardWriteFailed {
                    detail: "GlobalLock failed".into(),
                });
            }
            // SAFETY: `ptr` is the locked block GlobalAlloc just made with `bytes.len()` bytes; source and destination cannot overlap; the block is unlocked once.
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
                let _ = GlobalUnlock(handle);
            }
            Ok(Self(handle))
        }

        fn clipboard_handle(&self) -> HANDLE {
            HANDLE(self.0.0)
        }

        fn disarm(&mut self) {
            self.0 = HGLOBAL(core::ptr::null_mut());
        }
    }

    impl Drop for GlobalBlock {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                // SAFETY: `disarm` nulls the handle once ownership passes to the clipboard, so a non-null block is still ours and is freed exactly once.
                unsafe {
                    let _ = GlobalFree(Some(self.0));
                }
            }
        }
    }

    fn prepare_blocks(
        snapshot: &ClipboardSnapshot,
    ) -> Result<Vec<(u32, GlobalBlock)>, RefuseReason> {
        snapshot
            .preserved_data
            .iter()
            .map(|(format, bytes)| Ok((*format, GlobalBlock::from_bytes(bytes)?)))
            .collect()
    }

    /// Read the clipboard sequence number.
    pub fn sequence() -> u32 {
        // SAFETY: no arguments and no preconditions.
        unsafe { GetClipboardSequenceNumber() }
    }

    fn is_serialized_global_format(format: u32) -> bool {
        // Win32 standard formats with self-contained serialized payloads.
        // In particular, exclude CF_BITMAP, CF_METAFILEPICT, CF_PALETTE,
        // CF_ENHMETAFILE, owner-display formats, and unknown registered
        // formats: copying their HGLOBAL bytes would not duplicate the
        // referenced GDI/owner state safely.
        matches!(format, 1 | 4..=8 | 10..=13 | 15..=17)
    }

    fn copy_out(handle: HANDLE, used: usize) -> Option<Vec<u8>> {
        // SAFETY: `handle` is the clipboard's data handle, valid while the clipboard is open.
        let size = unsafe { GlobalSize(HGLOBAL(handle.0)) };
        if size == 0 || !super::fits_snapshot_budget(used, size) {
            return None;
        }
        // SAFETY: `handle` is a live global memory block (ours, or the clipboard's while it is open); the lock is released below.
        let ptr = unsafe { GlobalLock(HGLOBAL(handle.0)) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: the pointer is valid for reads of exactly that many bytes (locked block of GlobalSize bytes / the live `units` buffer) and is not written while the slice lives.
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
        // SAFETY: pairs with the successful GlobalLock above on the same handle.
        unsafe {
            let _ = GlobalUnlock(HGLOBAL(handle.0));
        }
        Some(bytes)
    }

    /// Take the controlled snapshot: sequence number, every format with a
    /// preservation decision, and the current text (requirements 12, 13).
    ///
    /// Only known serialized formats backed by movable global memory are
    /// considered preservable. Handle-based and unknown registered formats
    /// are conservatively refused even if a raw memory copy appears possible.
    pub fn snapshot() -> Result<ClipboardSnapshot, RefuseReason> {
        let _open = ClipboardGuard::open()?;
        // Take the sequence while the clipboard is open so the enumeration
        // corresponds to this exact clipboard state. A subsequent user copy
        // is detected by the caller's pre-write sequence check.
        let sequence = sequence();
        let mut formats = Vec::new();
        let mut text = None;
        let mut preserved_data = Vec::new();
        let mut copied = 0usize;
        let mut format = 0u32;
        loop {
            // SAFETY: sets this thread's last-error value; no preconditions.
            unsafe { SetLastError(WIN32_ERROR(0)) };
            // SAFETY: the clipboard is open (guard held); `format` is a plain integer.
            let next = unsafe { EnumClipboardFormats(format) };
            if next == 0 {
                // SAFETY: reads this thread's last-error value; no preconditions.
                let error = unsafe { GetLastError() };
                if error.0 != 0 {
                    return Err(RefuseReason::ClipboardUnavailable {
                        detail: format!("EnumClipboardFormats failed with Win32 error {}", error.0),
                    });
                }
                break;
            }
            format = next;
            let mut capability = FormatCapability::CannotPreserve;
            if is_serialized_global_format(format) {
                // SAFETY: the clipboard is open (guard held); the returned handle is only read while it stays open.
                if let Ok(handle) = unsafe { GetClipboardData(format) } {
                    if handle.0.is_null() {
                        // Delayed rendering: we cannot copy the bytes out now.
                    } else if let Some(bytes) = copy_out(handle, copied) {
                        copied += bytes.len();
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
            }
            formats.push(ClipboardFormatEntry { format, capability });
        }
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
        // Allocate before EmptyClipboard: allocation failure must never erase
        // the user's current clipboard. The RAII block frees memory unless
        // SetClipboardData accepts ownership.
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        let bytes =
            // SAFETY: the pointer is valid for reads of exactly that many bytes (locked block of GlobalSize bytes / the live `units` buffer) and is not written while the slice lives.
            unsafe { core::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2) };
        let mut text_block = GlobalBlock::from_bytes(bytes)?;
        let open = ClipboardGuard::open()?;
        // Re-run the preservation policy while holding the clipboard lock;
        // the public adapter must be safe even if called without Injector.
        decide_fallback(snapshot, sequence())?;
        // SAFETY: the clipboard is open by our owner window (guard held).
        unsafe { EmptyClipboard() }.map_err(|e| RefuseReason::ClipboardWriteFailed {
            detail: format!("EmptyClipboard failed: {e}"),
        })?;

        // SAFETY: the clipboard is open (guard held); on success ownership of the block passes to the system and the guard stops freeing it.
        match unsafe { SetClipboardData(CF_UNICODETEXT, Some(text_block.clipboard_handle())) } {
            Ok(_) => {
                text_block.disarm(); // system owns the HGLOBAL now
                let sequence_in_lock = sequence();
                drop(open);
                // Windows may bump the sequence number again when the
                // clipboard is closed (observed on Windows Server CI). The
                // value that later restore checks must be the one after
                // close. Read it, then confirm we still own the clipboard:
                // if another program copied in between, return the
                // in-lock value, which can no longer match, so restore is
                // skipped and the user's new copy is never overwritten.
                let sequence_after_close = sequence();
                let owner = clipboard_owner()?;
                // SAFETY: no arguments and no preconditions.
                let still_ours = unsafe { GetClipboardOwner() }.is_ok_and(|now| now == owner);
                if still_ours {
                    Ok(sequence_after_close)
                } else {
                    Ok(sequence_in_lock)
                }
            }
            Err(error) => {
                // EmptyClipboard already removed the prior formats. Re-open
                // only if the sequence is still ours; restore() performs that
                // compare while holding the clipboard lock, so a concurrent
                // user copy is never overwritten.
                let sequence_after_empty = sequence();
                drop(open);
                let rollback = restore(snapshot, sequence_after_empty);
                let detail = match rollback {
                    Ok(()) => {
                        format!("SetClipboardData failed: {error}; original clipboard restored")
                    }
                    Err(restore_error) => format!(
                        "SetClipboardData failed: {error}; original clipboard restore failed: {restore_error}"
                    ),
                };
                Err(RefuseReason::ClipboardWriteFailed { detail })
            }
        }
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
        // Validate the snapshot and prepare all format blocks before
        // EmptyClipboard. This moves every recoverable allocation failure
        // ahead of the destructive operation.
        decide_fallback(snapshot, snapshot.sequence)?;
        let mut blocks = prepare_blocks(snapshot)?;
        let _open = ClipboardGuard::open()?;
        if sequence() != sequence_after_our_write {
            return Err(RefuseReason::ClipboardChangedSinceCapture);
        }
        // SAFETY: the clipboard is open by our owner window (guard held).
        unsafe { EmptyClipboard() }.map_err(|e| RefuseReason::ClipboardWriteFailed {
            detail: format!("EmptyClipboard during restore failed: {e}"),
        })?;
        for (format, block) in &mut blocks {
            // SAFETY: the clipboard is open (guard held); on success ownership of the block passes to the system and the guard stops freeing it.
            unsafe { SetClipboardData(*format, Some(block.clipboard_handle())) }.map_err(|e| {
                RefuseReason::ClipboardWriteFailed {
                    detail: format!("SetClipboardData({format}) during restore failed: {e}"),
                }
            })?;
            block.disarm(); // system owns this format's HGLOBAL
        }
        Ok(())
    }

    /// Guarded write used by the injector: policy check + controlled write.
    pub fn controlled_write(snapshot: &ClipboardSnapshot, text: &str) -> Result<u32, RefuseReason> {
        decide_fallback(snapshot, sequence())?;
        write_text(snapshot, text)
    }
}
