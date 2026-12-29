//! Focus capture, tracking and revalidation (pure decisions, Win32 capture).
//!
//! The pure functions ([`revalidate`], [`classify_target_with`]) run and are
//! tested on every platform; the Win32 capture/query adapters compile on
//! Windows only.
//!
//! Target acceptance (Step 2):
//!
//! * Sones' own windows, password fields (style bit, `EM_GETPASSWORDCHAR`
//!   or UI Automation `IsPassword`), denied applications and elevated
//!   targets (UIPI) are always refused, in that order;
//! * classic Win32 text controls ([`SUPPORTED_CLASSES`]) are accepted when
//!   enabled and not read-only;
//! * any other control is accepted only when UI Automation reports an
//!   editable element ([`crate::injection::UiaFacts::editable`]: enabled,
//!   keyboard-focusable, writable ValuePattern or a TextPattern that is not
//!   read-only) in an application on the allow list. This covers browser
//!   text fields, Word, the new Notepad and WinForms/WPF EMR forms.

use crate::injection::{CurrentFocus, FocusTarget, RefuseReason, WindowId};

/// Window classes accepted as injection targets without UI Automation
/// (case-insensitive).
///
/// Standard `EDIT`, RichEdit (`RichEdit`, `RichEdit20A/W`, `RichEdit50W`)
/// and the Windows 11 Notepad editor (`RichEditD2DPT`). Other controls
/// need an editable UI Automation element; extra classes can be allowed via
/// [`crate::injection::InjectorConfig::extra_target_classes`].
pub const SUPPORTED_CLASSES: &[&str] = &[
    "edit",
    "richedit",
    "richedit20a",
    "richedit20w",
    "richedit50w",
    "richeditd2dpt",
];

/// `ES_READONLY` style bit: the control rejects typed input.
pub const ES_READONLY: i32 = 0x0800;

/// `ES_PASSWORD` style bit: the control masks its text (password field).
///
/// Low style bits are class-specific, so the bit is only read for edit-like
/// classes (see [`edit_like_class`]): the classic list, and any class whose
/// name contains `edit` or `textbox` (WinForms `WindowsForms10.EDIT…`,
/// Delphi `TEdit`, VB6 `ThunderTextBox`). Fail-closed: a false refusal only
/// holds the text for recovery. Other controls rely on UI Automation's
/// `IsPassword`.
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

/// Default `injection.allow_apps`: `*` accepts UI Automation text fields
/// in every application that is not denied.
pub const DEFAULT_ALLOW_APPS: &[&str] = &["*"];

/// Default `injection.deny_apps` (lower-case executable names).
///
/// * terminals and shells — typed text can run commands, and console
///   windows have no verifiable text field;
/// * password managers and credential/UAC prompts;
/// * remote-desktop / VM / remote-support viewers (incl. Citrix): the field
///   on the remote side cannot be checked (password guard, window binding),
///   so keystrokes would go to an unverified target;
/// * Sones itself (a second instance) and the Hark desktop app.
pub const DEFAULT_DENY_APPS: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "powershell_ise.exe",
    "windowsterminal.exe",
    "wt.exe",
    "openconsole.exe",
    "conhost.exe",
    "wsl.exe",
    "bash.exe",
    "mintty.exe",
    "putty.exe",
    "kitty.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "keepass.exe",
    "keepassxc.exe",
    "1password.exe",
    "bitwarden.exe",
    "consent.exe",
    "credentialuibroker.exe",
    "logonui.exe",
    "mstsc.exe",
    "msrdc.exe",
    "vmconnect.exe",
    "vncviewer.exe",
    "anydesk.exe",
    "teamviewer.exe",
    "wfica32.exe",
    "cdviewer.exe",
    "sones.exe",
    "hark.exe",
];

/// Which applications may receive text (`injection.allow_apps` /
/// `injection.deny_apps`). Names are lower-case executable file names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetPolicy {
    /// Applications whose UI Automation-only text fields are accepted;
    /// `*` means every application. Classic Win32 edit controls are
    /// accepted in any application that is not denied.
    pub allow_apps: Vec<String>,
    /// Applications that never receive text (wins over `allow_apps`).
    pub deny_apps: Vec<String>,
}

impl Default for TargetPolicy {
    fn default() -> Self {
        Self {
            allow_apps: DEFAULT_ALLOW_APPS.iter().map(|s| s.to_string()).collect(),
            deny_apps: DEFAULT_DENY_APPS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl TargetPolicy {
    fn matches(list: &[String], exe: &str) -> bool {
        list.iter()
            .any(|entry| entry == "*" || entry.eq_ignore_ascii_case(exe))
    }

    /// True when `exe` is on the deny list (an unknown, empty name is
    /// never denied by name; it is still subject to every other check).
    pub fn denied(&self, exe: &str) -> bool {
        !exe.is_empty()
            && self
                .deny_apps
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(exe))
    }

    /// True when UI Automation-only targets in `exe` are accepted.
    pub fn allows_uia(&self, exe: &str) -> bool {
        Self::matches(&self.allow_apps, exe)
    }
}

/// True for classes whose low style bits follow the edit-control layout
/// (`ES_PASSWORD`, `ES_READONLY`).
pub fn edit_like_class(class: &str) -> bool {
    let lower = class.to_ascii_lowercase();
    SUPPORTED_CLASSES.contains(&lower.as_str())
        || lower.contains("edit")
        || lower.contains("textbox")
}

/// Revalidate a captured [`FocusTarget`] against the current focus state
/// (requirements 6, 8).
///
/// Order: the target must still exist, the foreground window must be the
/// captured one, the focused control must be the captured one, the control
/// class must be unchanged (HWND reuse detection), the owning process must
/// be unchanged, and — when UI Automation identified the element at
/// capture — the focused element must be the same one (two fields of one
/// browser page share an HWND). An element that cannot be identified now
/// counts as changed (fail closed).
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
    if target.process_id != 0 && now.process_id != target.process_id {
        return Err(RefuseReason::ProcessChanged {
            expected: target.process_id,
            actual: now.process_id,
        });
    }
    if !target.element_id.is_empty() && now.element_id != target.element_id {
        return Err(RefuseReason::ElementChanged);
    }
    Ok(())
}

/// Classify whether `now`'s focused control can receive injected text with
/// the default [`TargetPolicy`] (requirement 15).
pub fn classify_target(now: &CurrentFocus, extra_classes: &[String]) -> Result<(), RefuseReason> {
    classify_target_with(now, extra_classes, &TargetPolicy::default())
}

/// Classify whether `now`'s focused control can receive injected text
/// (requirement 15, Step 2).
///
/// Order: Sones' own windows ([`RefuseReason::OwnWindow`]), password fields
/// ([`RefuseReason::PasswordField`]: the platform signal, UI Automation
/// `IsPassword`, or the [`ES_PASSWORD`] bit on an edit-like class), denied
/// applications ([`RefuseReason::AppNotAllowed`]), elevated targets
/// ([`RefuseReason::ElevatedTarget`]), then the control itself: a classic
/// class from [`SUPPORTED_CLASSES`] or `extra_classes` must be enabled and
/// not read-only; anything else needs an editable UI Automation element in
/// an allowed application.
pub fn classify_target_with(
    now: &CurrentFocus,
    extra_classes: &[String],
    policy: &TargetPolicy,
) -> Result<(), RefuseReason> {
    if now.own_window
        || OWN_WINDOW_CLASSES
            .iter()
            .any(|own| own.eq_ignore_ascii_case(&now.focus_class))
    {
        return Err(RefuseReason::OwnWindow);
    }
    let style_password = edit_like_class(&now.focus_class) && now.focus_style & ES_PASSWORD != 0;
    let uia_password = now.uia.as_ref().is_some_and(|facts| facts.is_password);
    if now.focus_password || style_password || uia_password {
        return Err(RefuseReason::PasswordField);
    }
    if policy.denied(&now.exe_name) {
        return Err(RefuseReason::AppNotAllowed {
            exe: now.exe_name.clone(),
        });
    }
    if now.elevated {
        return Err(RefuseReason::ElevatedTarget);
    }
    let class = now.focus_class.to_ascii_lowercase();
    let classic = SUPPORTED_CLASSES.contains(&class.as_str())
        || extra_classes
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&now.focus_class));
    if classic {
        if now.focus_style & ES_READONLY != 0
            || now
                .uia
                .as_ref()
                .is_some_and(|facts| facts.value_read_only == Some(true))
        {
            return Err(RefuseReason::ReadOnlyControl);
        }
        if !now.focus_enabled || now.focus_style & WS_DISABLED != 0 {
            return Err(RefuseReason::ControlDisabled);
        }
        return Ok(());
    }
    let Some(facts) = now.uia.as_ref() else {
        return Err(RefuseReason::UnsupportedControl {
            class: now.focus_class.clone(),
        });
    };
    if !now.focus_enabled || now.focus_style & WS_DISABLED != 0 || !facts.enabled {
        return Err(RefuseReason::ControlDisabled);
    }
    if !facts.editable() {
        if facts.value_read_only == Some(true) || facts.text_read_only == Some(Some(true)) {
            return Err(RefuseReason::ReadOnlyControl);
        }
        return Err(RefuseReason::UnsupportedControl {
            class: now.focus_class.clone(),
        });
    }
    if !policy.allows_uia(&now.exe_name) {
        return Err(RefuseReason::AppNotAllowed {
            exe: now.exe_name.clone(),
        });
    }
    Ok(())
}

/// Build a [`FocusTarget`] from raw parts (used by the Win32 capture adapter
/// and by tests). Process and element identity are left unknown; see
/// [`target_from_current`].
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
        process_id: 0,
        element_id: String::new(),
        exe_name: String::new(),
    }
}

/// Build a [`FocusTarget`] carrying the full identity (process, element,
/// executable) of a live focus snapshot.
pub fn target_from_current(
    current: &CurrentFocus,
    thread_id: u32,
    captured_at_ms: u64,
) -> FocusTarget {
    FocusTarget {
        process_id: current.process_id,
        element_id: current.element_id.clone(),
        exe_name: current.exe_name.clone(),
        ..make_target(
            current.foreground,
            current.focus,
            thread_id,
            &current.focus_class,
            captured_at_ms,
        )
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
        process_id: 0,
        exe_name: String::new(),
        element_id: String::new(),
        uia: None,
        elevated: false,
    }
}

#[cfg(windows)]
mod win32 {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Controls::EM_GETPASSWORDCHAR;
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use windows::Win32::UI::WindowsAndMessaging::{
        GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
        GetWindowLongW, GetWindowThreadProcessId, IsWindow, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    };

    use super::{OWN_WINDOW_CLASSES, edit_like_class, make_current, target_from_current};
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
    pub(crate) fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: `buf` is a live local array; the call writes at most its length.
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        if n <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..n as usize])
    }

    /// Is the window still a live HWND?
    fn alive(hwnd: HWND) -> bool {
        // SAFETY: accepts any handle value, valid or stale; nothing is dereferenced.
        unsafe { IsWindow(Some(hwnd)) }.as_bool()
    }

    fn focused_child(foreground: HWND, thread_id: u32) -> HWND {
        let mut info = GUITHREADINFO {
            cbSize: core::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a live local with `cbSize` set as the API requires.
        let focus = unsafe { GetGUIThreadInfo(thread_id, &mut info) }
            .map(|_| info.hwndFocus)
            .unwrap_or(HWND::default());
        if focus.0.is_null() { foreground } else { focus }
    }

    /// Owned process handle, closed on drop.
    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by this code, is owned here and closed exactly once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn open_process(pid: u32) -> Option<Handle> {
        // SAFETY: plain query-only open of a pid; the handle is owned by the returned guard.
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .ok()
            .map(Handle)
    }

    /// Lower-case executable file name of `pid` (empty when unknown).
    pub(crate) fn exe_name(pid: u32) -> String {
        let Some(process) = open_process(pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` is a live local buffer and `len` holds its length in UTF-16 units, as the API requires.
        let ok = unsafe {
            QueryFullProcessImageNameW(
                process.0,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        if ok.is_err() {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    /// Mandatory integrity level (RID) of a process token; `None` when it
    /// cannot be read.
    fn integrity_of(process: HANDLE) -> Option<u32> {
        let mut token = HANDLE::default();
        // SAFETY: `process` is a live process handle; the token handle is owned by the guard below.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
        let token = Handle(token);
        let mut needed = 0u32;
        // SAFETY: `token` is a live token handle; the output buffer is either absent (size query) or `buf`, at least `needed` bytes and 8-byte aligned.
        let _ = unsafe { GetTokenInformation(token.0, TokenIntegrityLevel, None, 0, &mut needed) };
        if needed == 0 || needed > 4096 {
            return None;
        }
        // u64 storage keeps the TOKEN_MANDATORY_LABEL pointer-aligned.
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: `token` is a live token handle; the output buffer is either absent (size query) or `buf`, at least `needed` bytes and 8-byte aligned.
        unsafe {
            GetTokenInformation(
                token.0,
                TokenIntegrityLevel,
                Some(buf.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }
        .ok()?;
        // SAFETY: `buf` holds the TOKEN_MANDATORY_LABEL GetTokenInformation just wrote, is 8-byte aligned (u64 storage) and outlives `label`.
        let label = unsafe { &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL) };
        let sid = label.Label.Sid;
        if sid.0.is_null() {
            return None;
        }
        // SAFETY: `sid` points into `buf`, which holds the label GetTokenInformation just wrote and outlives this read.
        let count = unsafe { *GetSidSubAuthorityCount(sid) };
        if count == 0 {
            return None;
        }
        // SAFETY: `sid` points into the live `buf`, and the index is below the sub-authority count read just above.
        Some(unsafe { *GetSidSubAuthority(sid, u32::from(count) - 1) })
    }

    /// True when `pid` runs at a higher integrity level than Sones, so UIPI
    /// would drop synthesized input. A target whose level cannot be read is
    /// treated as higher (fail closed); Sones' own level defaults to medium.
    pub(crate) fn elevated_above_us(pid: u32) -> bool {
        // SAFETY: no arguments and no preconditions.
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            return false;
        }
        const MEDIUM: u32 = 0x2000;
        // SAFETY: returns a pseudo-handle that needs no closing; no preconditions.
        let ours = integrity_of(unsafe { GetCurrentProcess() }).unwrap_or(MEDIUM);
        match open_process(pid).and_then(|process| integrity_of(process.0)) {
            Some(theirs) => theirs > ours,
            None => true,
        }
    }

    /// Capture the foreground window + focused child control with its full
    /// identity (requirements 1, 2). Call this *before* showing any overlay.
    pub fn capture(captured_at_ms: u64) -> Result<FocusTarget, RefuseReason> {
        capture_with_current(captured_at_ms).map(|(target, _)| target)
    }

    /// One focus snapshot, returned both as the bound target and as the
    /// live state it was taken from (so capture and classification can
    /// never describe two different moments).
    pub fn capture_with_current(
        captured_at_ms: u64,
    ) -> Result<(FocusTarget, CurrentFocus), RefuseReason> {
        let current = query_current()?;
        // SAFETY: accepts any window handle; the optional out-pointer is a live local.
        let thread_id = unsafe { GetWindowThreadProcessId(id_hwnd(current.foreground), None) };
        Ok((
            target_from_current(&current, thread_id, captured_at_ms),
            current,
        ))
    }

    /// True when an edit-like control reports a password character
    /// (`EM_GETPASSWORDCHAR`). Sent with a short timeout and
    /// `SMTO_ABORTIFHUNG` so a hung target can never block dictation; a
    /// timeout reads as "not known to be a password field" and the
    /// `ES_PASSWORD` style and UI Automation checks still apply.
    fn password_char_set(focus: HWND, class: &str) -> bool {
        if !edit_like_class(class) {
            // Only edit-style classes define this message.
            return false;
        }
        let mut result = 0usize;
        // SAFETY: the message carries no pointers; `result` is a live local out-value and the timeout bounds the wait.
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
        // SAFETY: accepts any window handle; the optional out-pointer is a live local.
        unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) };
        // SAFETY: no arguments and no preconditions.
        if pid != unsafe { GetCurrentProcessId() } {
            return false;
        }
        let class = class_name(foreground);
        OWN_WINDOW_CLASSES
            .iter()
            .any(|own| own.eq_ignore_ascii_case(&class))
    }

    /// Snapshot the *current* focus state for revalidation (requirement 6),
    /// including the owning process, its executable name and integrity, and
    /// — for windows of other processes — the UI Automation focused element
    /// (`IsPassword`, editability, runtime id).
    pub fn query_current() -> Result<CurrentFocus, RefuseReason> {
        // SAFETY: no arguments and no preconditions.
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            return Err(RefuseReason::NoForegroundWindow);
        }
        // SAFETY: accepts any window handle; the optional out-pointer is a live local.
        let thread_id = unsafe { GetWindowThreadProcessId(foreground, None) };
        let focus = focused_child(foreground, thread_id);
        let focus_alive = alive(focus);
        let style = if focus_alive {
            // SAFETY: reads a window long of a live (checked) window; nothing is dereferenced.
            unsafe { GetWindowLongW(focus, GWL_STYLE) }
        } else {
            0
        };
        // SAFETY: accepts any window handle; nothing is dereferenced.
        let enabled = focus_alive && unsafe { IsWindowEnabled(focus) }.as_bool();
        let class = class_name(focus);
        let password = focus_alive && password_char_set(focus, &class);
        let mut pid = 0u32;
        // SAFETY: accepts any window handle; the optional out-pointer is a live local.
        unsafe { GetWindowThreadProcessId(focus, Some(&mut pid)) };
        // SAFETY: no arguments and no preconditions.
        let own_process = pid == unsafe { GetCurrentProcessId() };
        // UI Automation is consulted for other processes only. Sones never
        // types into its own windows, and a UIA client querying windows of
        // its own process (possibly its own UI thread) is the documented
        // deadlock case; classic Win32 checks cover in-process controls.
        let uia = if focus_alive && !own_process {
            crate::injection::uia::focused_element(pid, &class)
        } else {
            None
        };
        let (element_id, facts) = match uia {
            Some(found) => (found.element_id, Some(found.facts)),
            None => (String::new(), None),
        };
        Ok(make_current(
            hwnd_id(foreground),
            hwnd_id(focus),
            &class,
            focus_alive,
            enabled,
            style,
        )
        .with_password(password)
        .with_own_window(is_own_window(foreground))
        .with_process(pid, &exe_name(pid))
        .with_uia(&element_id, facts)
        .with_elevated(!own_process && elevated_above_us(pid)))
    }
}

#[cfg(windows)]
pub use win32::{capture, capture_with_current, hwnd_id, id_hwnd, query_current};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::injection::{UIA_DOCUMENT, UIA_EDIT, UiaFacts};

    fn uia(control_type: i32) -> UiaFacts {
        UiaFacts {
            control_type,
            is_password: false,
            enabled: true,
            keyboard_focusable: true,
            value_read_only: None,
            text_read_only: None,
        }
    }

    fn other_app(class: &str, exe: &str, facts: Option<UiaFacts>) -> CurrentFocus {
        make_current(1, 2, class, true, true, 0)
            .with_process(77, exe)
            .with_uia("42.77.1", facts)
    }

    #[test]
    fn classic_edit_needs_no_uia() {
        assert_eq!(
            classify_target(&other_app("Edit", "notepad.exe", None), &[]),
            Ok(())
        );
        assert_eq!(
            classify_target(&other_app("RichEditD2DPT", "notepad.exe", None), &[]),
            Ok(())
        );
    }

    #[test]
    fn uia_editable_fields_are_accepted() {
        let input = UiaFacts {
            value_read_only: Some(false),
            ..uia(UIA_EDIT)
        };
        let word_doc = UiaFacts {
            text_read_only: Some(Some(false)),
            ..uia(UIA_DOCUMENT)
        };
        for (class, exe, facts) in [
            ("Chrome_RenderWidgetHostHWND", "chrome.exe", input.clone()),
            ("Chrome_RenderWidgetHostHWND", "msedge.exe", input.clone()),
            ("MozillaWindowClass", "firefox.exe", input.clone()),
            ("_WwG", "winword.exe", word_doc),
            (
                "WindowsForms10.EDIT.app.0.2bf8098_r6_ad1",
                "emr.exe",
                input.clone(),
            ),
            ("HwndWrapper[Emr;;1]", "emr.exe", input),
        ] {
            assert_eq!(
                classify_target(&other_app(class, exe, Some(facts)), &[]),
                Ok(()),
                "{class} / {exe}"
            );
        }
    }

    #[test]
    fn non_editable_or_unknown_uia_elements_are_refused() {
        let page = UiaFacts {
            value_read_only: Some(true),
            text_read_only: Some(Some(true)),
            ..uia(UIA_DOCUMENT)
        };
        assert_eq!(
            classify_target(
                &other_app("Chrome_RenderWidgetHostHWND", "chrome.exe", Some(page)),
                &[]
            ),
            Err(RefuseReason::ReadOnlyControl)
        );
        let mixed = UiaFacts {
            text_read_only: Some(None),
            ..uia(UIA_DOCUMENT)
        };
        assert!(matches!(
            classify_target(&other_app("_WwG", "winword.exe", Some(mixed)), &[]),
            Err(RefuseReason::UnsupportedControl { .. })
        ));
        let button = uia(50000);
        assert!(matches!(
            classify_target(&other_app("Button", "app.exe", Some(button)), &[]),
            Err(RefuseReason::UnsupportedControl { .. })
        ));
        assert!(matches!(
            classify_target(
                &other_app("Chrome_RenderWidgetHostHWND", "chrome.exe", None),
                &[]
            ),
            Err(RefuseReason::UnsupportedControl { .. })
        ));
        let not_focusable = UiaFacts {
            keyboard_focusable: false,
            value_read_only: Some(false),
            ..uia(UIA_EDIT)
        };
        assert!(classify_target(&other_app("X", "app.exe", Some(not_focusable)), &[]).is_err());
    }

    #[test]
    fn password_fields_are_always_refused() {
        let password = UiaFacts {
            is_password: true,
            value_read_only: Some(false),
            ..uia(UIA_EDIT)
        };
        // UIA IsPassword, even on a classic class and an allowed app.
        assert_eq!(
            classify_target(
                &other_app("Edit", "notepad.exe", Some(password.clone())),
                &[]
            ),
            Err(RefuseReason::PasswordField)
        );
        assert_eq!(
            classify_target(
                &other_app("Chrome_RenderWidgetHostHWND", "chrome.exe", Some(password)),
                &[]
            ),
            Err(RefuseReason::PasswordField)
        );
        // ES_PASSWORD on an edit-like (WinForms) class.
        let winforms = make_current(1, 2, "WindowsForms10.EDIT.app.0.1", true, true, ES_PASSWORD);
        assert_eq!(
            classify_target(&winforms, &[]),
            Err(RefuseReason::PasswordField)
        );
        // The bit is class-specific: ignored on a non-edit class.
        let other = other_app("_WwG", "winword.exe", None);
        let mut styled = other.clone();
        styled.focus_style = ES_PASSWORD;
        assert_eq!(classify_target(&other, &[]), classify_target(&styled, &[]));
    }

    #[test]
    fn deny_list_elevation_and_allow_list() {
        let editable = UiaFacts {
            value_read_only: Some(false),
            ..uia(UIA_EDIT)
        };
        assert_eq!(
            classify_target(&other_app("Edit", "CMD.exe", None), &[]),
            Err(RefuseReason::AppNotAllowed {
                exe: "cmd.exe".into()
            })
        );
        assert_eq!(
            classify_target(
                &other_app("Edit", "regedit.exe", None).with_elevated(true),
                &[]
            ),
            Err(RefuseReason::ElevatedTarget)
        );
        let policy = TargetPolicy {
            allow_apps: vec!["chrome.exe".into()],
            deny_apps: vec![],
        };
        assert_eq!(
            classify_target_with(
                &other_app(
                    "Chrome_RenderWidgetHostHWND",
                    "chrome.exe",
                    Some(editable.clone())
                ),
                &[],
                &policy
            ),
            Ok(())
        );
        assert_eq!(
            classify_target_with(
                &other_app("_WwG", "winword.exe", Some(editable)),
                &[],
                &policy
            ),
            Err(RefuseReason::AppNotAllowed {
                exe: "winword.exe".into()
            })
        );
        // Classic edits do not need the allow list, only "not denied".
        assert_eq!(
            classify_target_with(&other_app("Edit", "winword.exe", None), &[], &policy),
            Ok(())
        );
    }

    #[test]
    fn revalidate_checks_process_and_element_identity() {
        let now = other_app("Chrome_RenderWidgetHostHWND", "chrome.exe", None);
        let target = target_from_current(&now, 9, 0);
        assert_eq!(revalidate(&target, &now), Ok(()));
        let other_field = now.clone().with_uia("42.77.2", None);
        assert_eq!(
            revalidate(&target, &other_field),
            Err(RefuseReason::ElementChanged)
        );
        let unknown = now.clone().with_uia("", None);
        assert_eq!(
            revalidate(&target, &unknown),
            Err(RefuseReason::ElementChanged)
        );
        let reused = now.clone().with_process(78, "chrome.exe");
        assert_eq!(
            revalidate(&target, &reused),
            Err(RefuseReason::ProcessChanged {
                expected: 77,
                actual: 78
            })
        );
        // Targets captured without identity (tests, in-process controls)
        // keep the HWND/class checks only.
        let bare = make_target(1, 2, 9, "Chrome_RenderWidgetHostHWND", 0);
        assert_eq!(revalidate(&bare, &other_field), Ok(()));
    }
}
