//! Per-monitor DPI awareness for the native UI (Win32).
//!
//! Without a declaration Windows treats Sones as DPI-unaware: every window
//! is drawn at 96 DPI and bitmap-stretched on 125 % / 150 % displays, so
//! the round button looks blurry. [`enable_per_monitor_awareness`] opts the
//! process into Per-Monitor v2 (Windows 10 1703+) before any window exists;
//! on older systems it falls back to system awareness, and if both fail the
//! process stays unaware exactly as before.
//!
//! The newer user32 entry points are resolved at run time with
//! `GetProcAddress`, so the executable still loads on Windows versions
//! that lack them (no new import, no new dependency).

use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::SetProcessDPIAware;
use windows::core::{PCSTR, w};

/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` (a pseudo handle, -4).
const PER_MONITOR_AWARE_V2: isize = -4;

type SetContextFn = unsafe extern "system" fn(isize) -> i32;
type DpiForWindowFn = unsafe extern "system" fn(HWND) -> u32;

/// How the process ended up handling DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Awareness {
    /// Per-Monitor v2: windows get `WM_DPICHANGED` between monitors.
    PerMonitorV2,
    /// System DPI aware (pre-1703 fallback): one DPI for every monitor.
    System,
    /// Unchanged (the call failed or awareness was already fixed).
    Unaware,
}

fn user32_proc(name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    debug_assert_eq!(name.last(), Some(&0));
    // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
    let module = unsafe { GetModuleHandleW(w!("user32.dll")) }.ok()?;
    // SAFETY: `module` is user32's handle and `name` a NUL-terminated ASCII name.
    unsafe { GetProcAddress(module, PCSTR(name.as_ptr())) }
}

/// Opt the process into Per-Monitor v2 DPI awareness. Call once, before
/// the first window is created. Never fails: the result says what was
/// achieved.
pub fn enable_per_monitor_awareness() -> Awareness {
    if let Some(proc_) = user32_proc(b"SetProcessDpiAwarenessContext\0") {
        // SAFETY: the documented signature of SetProcessDpiAwarenessContext.
        let set: SetContextFn = unsafe { core::mem::transmute(proc_) };
        // SAFETY: `set` is SetProcessDpiAwarenessContext from user32, cast to its documented signature above; the context value is a documented constant.
        if unsafe { set(PER_MONITOR_AWARE_V2) } != 0 {
            return Awareness::PerMonitorV2;
        }
    }
    // SAFETY: no arguments and no preconditions.
    if unsafe { SetProcessDPIAware() }.as_bool() {
        Awareness::System
    } else {
        Awareness::Unaware
    }
}

/// The DPI of the monitor the window is on (`GetDpiForWindow`), or `None`
/// on systems without that call.
pub fn window_dpi(hwnd: HWND) -> Option<u32> {
    let proc_ = user32_proc(b"GetDpiForWindow\0")?;
    // SAFETY: the documented signature of GetDpiForWindow.
    let get: DpiForWindowFn = unsafe { core::mem::transmute(proc_) };
    // SAFETY: `get` is GetDpiForWindow from user32, cast to its documented signature above; any window handle is accepted.
    let dpi = unsafe { get(hwnd) };
    (dpi > 0).then_some(dpi)
}
