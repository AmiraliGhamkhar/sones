//! Focus capture, tracking and revalidation (pure decisions, Win32 capture).
//!
//! The pure functions ([`revalidate`], [`classify_target`]) run and are
//! tested on every platform; the Win32 capture/query adapters compile on
//! Windows only.

use crate::injection::{CurrentFocus, FocusTarget, RefuseReason, WindowId};

/// Window classes accepted as injection targets (case-insensitive).
///
/// Standard `EDIT`, RichEdit (`RichEdit`, `RichEdit20A/W`, `RichEdit50W`).
/// Anything else — including console windows — is refused and the text goes
/// to the recovery buffer; extra classes can be allowed via
/// [`crate::injection::InjectorConfig::extra_target_classes`].
pub const SUPPORTED_CLASSES: &[&str] = &[
    "edit",
    "richedit",
    "richedit20a",
    "richedit20w",
    "richedit50w",
];

/// `ES_READONLY` style bit: the control rejects typed input.
pub const ES_READONLY: i32 = 0x0800;

/// `ES_PASSWORD` style bit: the control masks its text (password field).
///
/// Low style bits are class-specific; Sones treats this bit as "password"
/// for every accepted class (fail-closed: a false refusal only holds the
/// text for recovery, a false accept could type into a password field).
pub const ES_PASSWORD: i32 = 0x0020;

/// Window classes of Sones' own user interface. Text is never typed into
/// them, even when one of them is (unexpectedly) foreground.
pub const OWN_WINDOW_CLASSES: &[&str] = &[
    "sones_overlay",
    "sones_caret_bubble",
    "sones_injection_lab_tool",
];

/// `WS_DISABLED` style bit: the control does not accept input at all.
pub const WS_DISABLED: i32 = 0x0800_0000;

/// Revalidate a captured [`FocusTarget`] against the current focus state
/// (requirements 6, 8).
///
/// Order: the target must still exist, the foreground window must be the
/// captured one, the focused control must be the captured one, and the
/// control class must be unchanged (HWND reuse detection).
pub fn revalidate(target: &FocusTarget, now: &CurrentFocus) -> Result<(), RefuseReason> {
    if !now.focus_alive {
        return Err(RefuseReason::TargetDestroyed);
    }
    if now.foreground != target.foreground {
        return Err(RefuseReason::ForegroundChanged {
            expected: target.foreground,
            actual: now.foreground,
        });
    }
    if now.focus != target.focus {
        return Err(RefuseReason::FocusChanged {
            expected: target.focus,
            actual: now.focus,
        });
    }
    if now.focus_class != target.focus_class {
        return Err(RefuseReason::ClassChanged {
            expected: target.focus_class.clone(),
            actual: now.focus_class.clone(),
        });
    }
    Ok(())
}

/// Classify whether `now`'s focused control can receive injected text
/// (requirement 15).
///
/// Order: Sones' own windows are refused first ([`RefuseReason::OwnWindow`]),
/// then password fields ([`RefuseReason::PasswordField`]: the platform's
/// password signal or the [`ES_PASSWORD`] style bit), then the class check.
/// Supported classes: [`SUPPORTED_CLASSES`] plus `extra_classes`
/// (case-insensitive). Read-only and disabled controls are refused even if
/// the class matches.
pub fn classify_target(now: &CurrentFocus, extra_classes: &[String]) -> Result<(), RefuseReason> {
    if now.own_window
        || OWN_WINDOW_CLASSES
            .iter()
            .any(|own| own.eq_ignore_ascii_case(&now.focus_class))
    {
        return Err(RefuseReason::OwnWindow);
    }
    if now.focus_password || now.focus_style & ES_PASSWORD != 0 {
        return Err(RefuseReason::PasswordField);
    }
    let class = now.focus_class.to_ascii_lowercase();
    let supported = SUPPORTED_CLASSES.contains(&class.as_str())
        || extra_classes
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&now.focus_class));
    if !supported {
        return Err(RefuseReason::UnsupportedControl {
            class: now.focus_class.clone(),
        });
    }
    if now.focus_style & ES_READONLY != 0 {
        return Err(RefuseReason::ReadOnlyControl);
    }
    if !now.focus_enabled || now.focus_style & WS_DISABLED != 0 {
        return Err(RefuseReason::ControlDisabled);
    }
    Ok(())
}

/// Build a [`FocusTarget`] from raw parts (used by the Win32 capture adapter
/// and by tests).
pub fn make_target(
    foreground: WindowId,
    focus: WindowId,
    thread_id: u32,
    focus_class: &str,
    captured_at_ms: u64,
) -> FocusTarget {
    FocusTarget {
        foreground,
        focus,
        thread_id,
        focus_class: focus_class.to_string(),
        captured_at_ms,
    }
}

/// Build a [`CurrentFocus`] from raw parts (used by the Win32 query adapter
/// and by tests).
pub fn make_current(
    foreground: WindowId,
    focus: WindowId,
    focus_class: &str,
    focus_alive: bool,
    focus_enabled: bool,
    focus_style: i32,
) -> CurrentFocus {
    CurrentFocus {
        foreground,
        focus,
        focus_class: focus_class.to_string(),
        focus_alive,
        focus_enabled,
        focus_style,
        focus_password: false,
        own_window: false,
    }
}

#[cfg(windows)]
mod win32 {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Controls::EM_GETPASSWORDCHAR;
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use windows::Win32::UI::WindowsAndMessaging::{
        GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
        GetWindowLongW, GetWindowThreadProcessId, IsWindow, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    };

    use super::{OWN_WINDOW_CLASSES, SUPPORTED_CLASSES, make_current, make_target};
    use crate::injection::{CurrentFocus, FocusTarget, RefuseReason, WindowId};

    /// HWND <-> portable id.
    pub fn hwnd_id(hwnd: HWND) -> WindowId {
        hwnd.0 as isize
    }

    /// Portable id -> HWND.
    pub fn id_hwnd(id: WindowId) -> HWND {
        HWND(id as *mut core::ffi::c_void)
    }

    /// Class name of a window (empty when it cannot be read).
    fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        if n <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..n as usize])
    }

    /// Is the window still a live HWND?
    fn alive(hwnd: HWND) -> bool {
        unsafe { IsWindow(Some(hwnd)) }.as_bool()
    }

    fn focused_child(foreground: HWND, thread_id: u32) -> HWND {
        let mut info = GUITHREADINFO {
            cbSize: core::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let focus = unsafe { GetGUIThreadInfo(thread_id, &mut info) }
            .map(|_| info.hwndFocus)
            .unwrap_or(HWND::default());
        if focus.0.is_null() { foreground } else { focus }
    }

    /// Capture the foreground window + focused child control (requirements
    /// 1, 2). Call this *before* showing any overlay window.
    pub fn capture(captured_at_ms: u64) -> Result<FocusTarget, RefuseReason> {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            return Err(RefuseReason::NoForegroundWindow);
        }
        let thread_id = unsafe { GetWindowThreadProcessId(foreground, None) };
        let focus = focused_child(foreground, thread_id);
        Ok(make_target(
            hwnd_id(foreground),
            hwnd_id(focus),
            thread_id,
            &class_name(focus),
            captured_at_ms,
        ))
    }

    /// True when an edit/RichEdit control reports a password character
    /// (`EM_GETPASSWORDCHAR`). Sent with a short timeout and
    /// `SMTO_ABORTIFHUNG` so a hung target can never block dictation; a
    /// timeout reads as "not known to be a password field" and the
    /// `ES_PASSWORD` style check still applies.
    fn password_char_set(focus: HWND, class: &str) -> bool {
        if !SUPPORTED_CLASSES.contains(&class.to_ascii_lowercase().as_str()) {
            // Only standard edit classes define this message.
            return false;
        }
        let mut result = 0usize;
        let ok = unsafe {
            SendMessageTimeoutW(
                focus,
                EM_GETPASSWORDCHAR,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                50,
                Some(&mut result),
            )
        };
        ok.0 != 0 && result != 0
    }

    /// True when `foreground` is one of Sones' own UI windows: same process
    /// and an own window class.
    fn is_own_window(foreground: HWND) -> bool {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) };
        if pid != unsafe { GetCurrentProcessId() } {
            return false;
        }
        let class = class_name(foreground);
        OWN_WINDOW_CLASSES
            .iter()
            .any(|own| own.eq_ignore_ascii_case(&class))
    }

    /// Snapshot the *current* focus state for revalidation (requirement 6).
    pub fn query_current() -> Result<CurrentFocus, RefuseReason> {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            return Err(RefuseReason::NoForegroundWindow);
        }
        let thread_id = unsafe { GetWindowThreadProcessId(foreground, None) };
        let focus = focused_child(foreground, thread_id);
        let focus_alive = alive(focus);
        let style = if focus_alive {
            unsafe { GetWindowLongW(focus, GWL_STYLE) }
        } else {
            0
        };
        let enabled = focus_alive && unsafe { IsWindowEnabled(focus) }.as_bool();
        let class = class_name(focus);
        let password = focus_alive && password_char_set(focus, &class);
        Ok(make_current(
            hwnd_id(foreground),
            hwnd_id(focus),
            &class,
            focus_alive,
            enabled,
            style,
        )
        .with_password(password)
        .with_own_window(is_own_window(foreground)))
    }
}

#[cfg(windows)]
pub use win32::{capture, hwnd_id, id_hwnd, query_current};
