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

/// Sones' own synthesized input is processed asynchronously after
/// `SendInput` returns, and `GetLastInputInfo` records it like any other
/// input. Input within this many milliseconds after our last `SendInput`
/// is attributed to Sones, never to the user (conservative: a real click
/// that close to a delivery does not count as an explicit choice).
pub const OWN_INPUT_SLACK_MS: u32 = 250;

/// Real Win32 platform: `SendInput`, clipboard APIs, focus capture.
pub struct Win32Platform {
    start: Instant,
    /// `GetTickCount` right after Sones' last own `SendInput`.
    last_own_input_tick: Option<u32>,
}

/// `a` is strictly later than `b` on the wrapping 32-bit tick clock.
fn tick_after(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

fn tick_now() -> u32 {
    // SAFETY: no arguments and no preconditions.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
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
            last_own_input_tick: None,
        }
    }
}

impl InjectionPlatform for Win32Platform {
    fn capture_focus(&mut self) -> Result<(FocusTarget, CurrentFocus), RefuseReason> {
        let now = self.now_ms();
        focus::capture_with_current(now)
    }

    fn query_focus(&mut self) -> Result<CurrentFocus, RefuseReason> {
        focus::query_current()
    }

    fn window_alive(&mut self, window: crate::injection::WindowId) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::IsWindow;
        // SAFETY: accepts any handle value, valid or stale; nothing is dereferenced.
        unsafe { IsWindow(Some(focus::id_hwnd(window))) }.as_bool()
    }

    fn send_unicode(&mut self, events: &[UnicodeEvent]) -> Result<usize, RefuseReason> {
        let result = sendinput::send_unicode_events(events);
        self.last_own_input_tick = Some(tick_now());
        result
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
        let result = sendinput::send_ctrl_v();
        self.last_own_input_tick = Some(tick_now());
        result
    }

    fn now_ms(&mut self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn send_backspaces(&mut self, count: usize) -> Result<usize, RefuseReason> {
        let result = sendinput::send_backspaces(count);
        self.last_own_input_tick = Some(tick_now());
        result
    }

    fn user_input_since(&mut self, since_ms: u64) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let now_ms = self.now_ms();
        let tick = tick_now();
        let ago = now_ms.saturating_sub(since_ms).min(u64::from(u32::MAX / 2)) as u32;
        let mut floor = tick.wrapping_sub(ago);
        if let Some(own) = self.last_own_input_tick {
            let own_end = own.wrapping_add(OWN_INPUT_SLACK_MS);
            if tick_after(own_end, floor) {
                floor = own_end;
            }
        }
        let mut info = LASTINPUTINFO {
            cbSize: core::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is a live local with `cbSize` set as the API requires.
        if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
            return false;
        }
        tick_after(info.dwTime, floor)
    }
}
