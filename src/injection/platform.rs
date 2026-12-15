//! Win32 implementation of [`InjectionPlatform`] (Windows only).
//!
//! Thin glue: focus capture/query from [`crate::injection::focus`] `win32`,
//! Unicode delivery from [`crate::injection::sendinput`], clipboard policy
//! enforcement from [`crate::injection::clipboard::win32`]. All decisions
//! stay in the pure core; this module only performs the calls.

use std::time::Instant;

use crate::injection::clipboard::ClipboardSnapshot;
use crate::injection::clipboard::win32 as clipboard_win32;
use crate::injection::focus;
use crate::injection::injector::InjectionPlatform;
use crate::injection::sendinput;
use crate::injection::unicode::UnicodeEvent;
use crate::injection::{CurrentFocus, FocusTarget, RefuseReason};

/// Real Win32 platform: `SendInput`, clipboard APIs, focus capture.
pub struct Win32Platform {
    start: Instant,
}

impl Default for Win32Platform {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32Platform {
    /// New platform handle (stateless; keeps a monotonic time origin).
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl InjectionPlatform for Win32Platform {
    fn capture_focus(&mut self) -> Result<(FocusTarget, CurrentFocus), RefuseReason> {
        let target = focus::capture(self.now_ms())?;
        let current = focus::query_current()?;
        Ok((target, current))
    }

    fn query_focus(&mut self) -> Result<CurrentFocus, RefuseReason> {
        focus::query_current()
    }

    fn window_alive(&mut self, window: crate::injection::WindowId) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::IsWindow;
        unsafe { IsWindow(Some(focus::id_hwnd(window))) }.as_bool()
    }

    fn send_unicode(&mut self, events: &[UnicodeEvent]) -> Result<usize, RefuseReason> {
        sendinput::send_unicode_events(events)
    }

    fn clipboard_snapshot(&mut self) -> Result<ClipboardSnapshot, RefuseReason> {
        clipboard_win32::snapshot()
    }

    fn clipboard_sequence(&mut self) -> u32 {
        clipboard_win32::sequence()
    }

    fn clipboard_write_text(
        &mut self,
        snapshot: &ClipboardSnapshot,
        text: &str,
    ) -> Result<u32, RefuseReason> {
        clipboard_win32::write_text(snapshot, text)
    }

    fn clipboard_restore(
        &mut self,
        snapshot: &ClipboardSnapshot,
        sequence_after_our_write: u32,
    ) -> Result<(), RefuseReason> {
        clipboard_win32::restore(snapshot, sequence_after_our_write)
    }

    fn send_paste(&mut self) -> Result<(), RefuseReason> {
        sendinput::send_ctrl_v()
    }

    fn now_ms(&mut self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn send_backspaces(&mut self, count: usize) -> Result<usize, RefuseReason> {
        sendinput::send_backspaces(count)
    }
}
