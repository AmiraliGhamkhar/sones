//! Interactive Windows injection lab (`sones --injection-lab`; Windows only).
//!
//! A Win32 test utility for **synthetic text only**: it never touches real
//! transcripts. It demonstrates and exercises the safety properties of the
//! injection stack against its own controls:
//!
//! * the target is captured **before** the floating status overlay is shown
//!   (requirement 1);
//! * the overlay is a `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`
//!   popup moved with `SWP_NOACTIVATE` — it can never steal focus
//!   (requirements 3–5);
//! * "Break focus" / "Destroy target" demonstrate that commits are refused
//!   (with visible recovery state) after focus changes or HWND destruction
//!   (requirements 8, 15, 16);
//! * recovery text is only replayed through the explicit "Replay recovery"
//!   button — never automatically (requirement 17).
//!
//! Clicking a button takes focus from the target edit; the inject handlers
//! restore focus to the *tracked* target edit first — an explicit user
//! action inside the lab window (real hosts commit from a hotkey or the
//! application itself, so focus never has to move).

#![allow(clippy::too_many_lines)]

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    ES_AUTOVSCROLL, ES_MULTILINE, GetMessageW, HMENU, LoadCursorW, MSG, PM_REMOVE, PeekMessageW,
    PostQuitMessage, RegisterClassW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SendMessageW, SetTimer, SetWindowPos, SetWindowTextW, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_DESTROY, WM_GETTEXT, WM_GETTEXTLENGTH, WM_TIMER,
    WNDCLASSW, WNDPROC, WS_BORDER, WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::injection::FocusTarget;
use crate::injection::injector::{CommitReport, Delivery, Injector, InjectorConfig, Strategy};
use crate::injection::platform::Win32Platform;

const ID_CAPTURE: usize = 101;
const ID_INJECT_SENDINPUT: usize = 102;
const ID_INJECT_CLIPBOARD: usize = 103;
const ID_BREAK_FOCUS: usize = 104;
const ID_DESTROY_TARGET: usize = 105;
const ID_RECREATE_TARGET: usize = 106;
const ID_REPLAY: usize = 107;
const ID_TAKE_RECOVERY: usize = 108;

const TIMER_TOOL_REFRESH: usize = 1;

/// Entry point for `sones --injection-lab`.
///
/// Returns the process exit code (0 on a clean session).
pub fn run() -> i32 {
    match lab_main() {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("injection lab failed: {reason}");
            1
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(buf: &[u16]) -> windows::core::PCWSTR {
    windows::core::PCWSTR(buf.as_ptr())
}

fn edit_style() -> WINDOW_STYLE {
    WINDOW_STYLE(
        WS_CHILD.0
            | WS_VISIBLE.0
            | WS_TABSTOP.0
            | WS_VSCROLL.0
            | ES_MULTILINE as u32
            | ES_AUTOVSCROLL as u32,
    )
}

struct LabWindows {
    main: HWND,
    target_edit: HWND,
    text_edit: HWND,
    status_edit: HWND,
    tool: HWND,
    tool_label: HWND,
    instance: HINSTANCE,
}

fn register_class(
    instance: HINSTANCE,
    name: &str,
    proc: WNDPROC,
    cursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR,
) -> Result<Vec<u16>, String> {
    let class_name = wide(name);
    let wclass = WNDCLASSW {
        style: Default::default(),
        lpfnWndProc: proc,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: Default::default(),
        hCursor: cursor,
        hbrBackground: HBRUSH(core::ptr::without_provenance_mut(16)), // COLOR_WINDOW + 1
        lpszMenuName: pcwstr(&[0]),
        lpszClassName: pcwstr(&class_name),
    };
    // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole program.
    let atom = unsafe { RegisterClassW(&wclass) };
    if atom == 0 {
        return Err(format!("RegisterClassW({name}) failed"));
    }
    Ok(class_name)
}

unsafe extern "system" fn lab_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DESTROY {
        // SAFETY: posts to this thread's queue; no preconditions.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // SAFETY: default handling of a message for our own window, with the arguments we received.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[allow(clippy::too_many_arguments)]
fn child(
    parent: HWND,
    instance: HINSTANCE,
    class: &str,
    title: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    id: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<HWND, String> {
    let class_w = wide(class);
    let title_w = wide(title);
    // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class was registered by this module; no create parameter is passed.
    unsafe {
        CreateWindowExW(
            ex_style,
            pcwstr(&class_w),
            pcwstr(&title_w),
            style,
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(core::ptr::without_provenance_mut(id))),
            Some(instance),
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW({class}) failed: {e}"))
}

fn set_text(hwnd: HWND, text: &str) {
    let buf = wide(text);
    // SAFETY: `buf` is a NUL-terminated UTF-16 buffer that outlives the call.
    let _ = unsafe { SetWindowTextW(hwnd, pcwstr(&buf)) };
}

fn read_text(hwnd: HWND) -> String {
    // SAFETY: a synchronous message to our own control; any pointer passed is a live local buffer of the size given.
    let len = unsafe { SendMessageW(hwnd, WM_GETTEXTLENGTH, None, None) }.0 as usize;
    let mut buf = vec![0u16; len + 1];
    // SAFETY: a synchronous message to our own control; any pointer passed is a live local buffer of the size given.
    let n = unsafe {
        SendMessageW(
            hwnd,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
    }
    .0 as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

fn append_status(hwnd: HWND, line: &str) {
    // SAFETY: a synchronous message to our own control; any pointer passed is a live local buffer of the size given.
    let _ = unsafe { SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(usize::MAX)), Some(LPARAM(-1))) };
    let buf = wide(line);
    // SAFETY: a synchronous message to our own control; any pointer passed is a live local buffer of the size given.
    let _ = unsafe {
        SendMessageW(
            hwnd,
            EM_REPLACESEL,
            Some(WPARAM(0)),
            Some(LPARAM(buf.as_ptr() as isize)),
        )
    };
}

/// Drain pending posted messages briefly so focus changes settle.
fn pump_messages(ms: u64) {
    let start = std::time::Instant::now();
    let mut msg = MSG::default();
    while start.elapsed().as_millis() < u128::from(ms) {
        // SAFETY: `msg` is a live local MSG the call fills.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: `msg` is the MSG just filled by GetMessageW/PeekMessageW on this thread.
            let _ = unsafe { TranslateMessage(&msg) };
            // SAFETY: `msg` is the MSG just filled by GetMessageW/PeekMessageW on this thread.
            unsafe { DispatchMessageW(&msg) };
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn config_of(strategy: Strategy) -> InjectorConfig {
    InjectorConfig {
        strategy,
        clipboard_fallback: true,
        ..InjectorConfig::default()
    }
}

struct Lab {
    windows: LabWindows,
    injector: Injector<Win32Platform>,
    target: Option<FocusTarget>,
}

impl Lab {
    fn status_line(&self) -> String {
        let recovery = self.injector.recovery().len();
        let target = match &self.target {
            Some(t) => format!(
                "target: fg={} focus={} class={}",
                t.foreground, t.focus, t.focus_class
            ),
            None => "target: (none — click Capture target)".to_string(),
        };
        format!(
            "{target}\nstrategy: SendInput primary, controlled clipboard fallback\nrecovery entries: {recovery}\nNOTE: synthetic text only; SendInput goes to the current input destination."
        )
    }

    fn refresh_tool(&self) {
        set_text(self.windows.tool_label, &self.status_line());
    }

    fn report_line(report: &CommitReport) -> String {
        let tried: Vec<&str> = report
            .tried
            .iter()
            .map(|d| match d {
                Delivery::SendInput => "SendInput",
                Delivery::ClipboardPaste => "clipboard",
            })
            .collect();
        let failure = report
            .failure
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "none".into());
        let restore = report
            .clipboard_restore
            .map(|r| format!("{r:?}"))
            .unwrap_or_else(|| "-".into());
        let restore_error = report
            .clipboard_restore_error
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "none".into());
        format!(
            "report: planned={} delivered={} recovered={} tried=[{}] failure={} clipboard_restore={} clipboard_restore_error={}",
            report.planned_units,
            report.delivered_units,
            report.recovered_text.chars().count(),
            tried.join(","),
            failure,
            restore,
            restore_error
        )
    }

    /// Explicit user action: capture the target (its own synthetic edit) and
    /// only then show the floating overlay (requirements 1, 3).
    fn on_capture(&mut self) {
        // Explicit user action: put focus into the synthetic target edit.
        // SAFETY: plain call on a window this module created; nothing is borrowed.
        let _ = unsafe { SetFocus(Some(self.windows.target_edit)) };
        pump_messages(30);
        match self.injector.capture_target() {
            Ok(target) => {
                self.target = Some(target);
                append_status(
                    self.windows.status_edit,
                    "capture: ok (overlay shown after capture)\n",
                );
                // Requirement 1/3: the overlay appears only after capture,
                // shown exclusively via SetWindowPos(SWP_NOACTIVATE).
                // SAFETY: plain call on a window this module created; nothing is borrowed.
                unsafe {
                    let _ = SetWindowPos(
                        self.windows.tool,
                        Some(HWND::default()),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
            Err(reason) => {
                append_status(
                    self.windows.status_edit,
                    &format!("capture refused: {reason}\n"),
                );
            }
        }
        self.refresh_tool();
    }

    fn on_inject(&mut self, strategy: Strategy) {
        let text = read_text(self.windows.text_edit);
        if text.is_empty() {
            append_status(
                self.windows.status_edit,
                "inject: synthetic text is empty\n",
            );
            return;
        }
        let target = match &self.target {
            Some(t) => t.clone(),
            None => {
                append_status(self.windows.status_edit, "inject: no target captured\n");
                return;
            }
        };
        self.injector.set_strategy(strategy);
        // Explicit user action: the user asked to inject this field's text.
        // SAFETY: plain call on a window this module created; nothing is borrowed.
        let _ = unsafe { SetFocus(Some(self.windows.target_edit)) };
        pump_messages(30);
        let report = self.injector.commit(&target, &text);
        append_status(
            self.windows.status_edit,
            &format!("{}\n", Self::report_line(&report)),
        );
        if !report.recovered_text.is_empty() {
            append_status(
                self.windows.status_edit,
                "undelivered text is in the recovery buffer (visible, not discarded)\n",
            );
        }
        self.refresh_tool();
    }

    fn on_break_focus(&mut self) {
        // Move focus to the *other* control, then attempt a commit WITHOUT
        // restoring focus: the safety property is demonstrated live — the
        // commit must refuse (FocusChanged) and park the text in recovery.
        // SAFETY: plain call on a window this module created; nothing is borrowed.
        let _ = unsafe { SetFocus(Some(self.windows.status_edit)) };
        pump_messages(30);
        match &self.target {
            Some(target) => {
                let target = target.clone();
                let text = read_text(self.windows.text_edit);
                let report = self.injector.commit(&target, &text);
                append_status(
                    self.windows.status_edit,
                    &format!("break-focus demo: {}\n", Self::report_line(&report)),
                );
            }
            None => append_status(
                self.windows.status_edit,
                "break-focus demo: no target captured\n",
            ),
        }
        self.refresh_tool();
    }

    fn on_destroy_target(&mut self) {
        // SAFETY: the window was created by this code on this thread and is destroyed once.
        if unsafe { DestroyWindow(self.windows.target_edit) }.is_ok() {
            // Demonstrate the destroyed-HWND refusal live.
            match &self.target {
                Some(target) => {
                    let target = target.clone();
                    let text = read_text(self.windows.text_edit);
                    let report = self.injector.commit(&target, &text);
                    append_status(
                        self.windows.status_edit,
                        &format!("destroy-target demo: {}\n", Self::report_line(&report)),
                    );
                }
                None => append_status(
                    self.windows.status_edit,
                    "target edit destroyed (no target was captured)\n",
                ),
            }
        }
        self.refresh_tool();
    }

    fn on_recreate_target(&mut self) {
        match child(
            self.windows.main,
            self.windows.instance,
            "EDIT",
            "",
            edit_style(),
            WS_EX_CLIENTEDGE,
            200,
            20,
            250,
            360,
            110,
        ) {
            Ok(hwnd) => {
                self.windows.target_edit = hwnd;
                append_status(
                    self.windows.status_edit,
                    "target edit recreated — capture again before injecting\n",
                );
            }
            Err(e) => append_status(self.windows.status_edit, &format!("{e}\n")),
        }
        self.refresh_tool();
    }

    fn on_take_recovery(&mut self) {
        let entries = self.injector.recovery_mut().take_all();
        if entries.is_empty() {
            append_status(self.windows.status_edit, "recovery: buffer is empty\n");
            return;
        }
        let mut joined = String::new();
        for entry in &entries {
            joined.push_str(&entry.text);
        }
        set_text(self.windows.text_edit, &joined);
        append_status(
            self.windows.status_edit,
            &format!(
                "recovery: took {} entries into the synthetic text field (explicit user action)\n",
                entries.len()
            ),
        );
        self.refresh_tool();
    }

    fn on_replay(&mut self) {
        let id = match self.injector.recovery().entries().first() {
            Some(e) => e.id,
            None => {
                append_status(
                    self.windows.status_edit,
                    "replay: recovery buffer is empty\n",
                );
                return;
            }
        };
        let target = match &self.target {
            Some(t) => t.clone(),
            None => {
                append_status(self.windows.status_edit, "replay: no target captured\n");
                return;
            }
        };
        // Explicit user action: replay into the tracked target only.
        // SAFETY: plain call on a window this module created; nothing is borrowed.
        let _ = unsafe { SetFocus(Some(self.windows.target_edit)) };
        pump_messages(30);
        match self.injector.replay_recovered(id, &target) {
            Ok(report) => {
                append_status(
                    self.windows.status_edit,
                    &format!(
                        "replay (explicit user action): {}\n",
                        Self::report_line(&report)
                    ),
                );
            }
            Err(err) => {
                append_status(self.windows.status_edit, &format!("replay failed: {err}\n"));
            }
        }
        self.refresh_tool();
    }

    fn on_command(&mut self, id: usize) {
        match id {
            ID_CAPTURE => self.on_capture(),
            ID_INJECT_SENDINPUT => self.on_inject(Strategy::SendInputOnly),
            ID_INJECT_CLIPBOARD => self.on_inject(Strategy::ClipboardOnly),
            ID_BREAK_FOCUS => self.on_break_focus(),
            ID_DESTROY_TARGET => self.on_destroy_target(),
            ID_RECREATE_TARGET => self.on_recreate_target(),
            ID_REPLAY => self.on_replay(),
            ID_TAKE_RECOVERY => self.on_take_recovery(),
            _ => {}
        }
    }
}

fn lab_main() -> Result<(), String> {
    let instance_raw =
        // SAFETY: a null module name asks for this executable's own handle; nothing is borrowed.
        unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let instance = HINSTANCE(instance_raw.0);
    // SAFETY: loads a predefined system cursor (no instance); nothing is borrowed.
    let cursor = unsafe {
        LoadCursorW(
            None,
            windows::core::PCWSTR(core::ptr::without_provenance(32512)),
        )
    }
    .map_err(|e| format!("LoadCursorW: {e}"))?;

    let class_main = register_class(instance, "sones_injection_lab", Some(lab_wnd_proc), cursor)?;
    let _class_tool = register_class(
        instance,
        "sones_injection_lab_tool",
        Some(lab_wnd_proc),
        cursor,
    )?;

    let main_w = wide("sones injection lab — SYNTHETIC TEXT ONLY");
    // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class was registered by this module; no create parameter is passed.
    let main = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            pcwstr(&class_main),
            pcwstr(&main_w),
            WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            640,
            520,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW(main): {e}"))?;

    let target_edit = child(
        main,
        instance,
        "EDIT",
        "type here when injecting (synthetic target)",
        edit_style(),
        WS_EX_CLIENTEDGE,
        200,
        20,
        250,
        360,
        110,
    )?;
    let text_edit = child(
        main,
        instance,
        "EDIT",
        "synthetic test text — متن آزمایشی ۱۲۳، فقط برای آزمایش.",
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | WS_BORDER.0),
        WINDOW_EX_STYLE(0),
        201,
        20,
        120,
        600,
        24,
    )?;
    let status_edit = child(
        main,
        instance,
        "EDIT",
        "",
        WINDOW_STYLE(edit_style().0 | 0x0800), // + ES_READONLY
        WS_EX_CLIENTEDGE,
        202,
        20,
        380,
        600,
        90,
    )?;

    let labels: [(usize, &str, i32, i32); 8] = [
        (ID_CAPTURE, "1. Capture target", 20, 420),
        (ID_INJECT_SENDINPUT, "2. Inject (SendInput)", 180, 420),
        (ID_INJECT_CLIPBOARD, "3. Inject (clipboard)", 340, 420),
        (ID_BREAK_FOCUS, "4. Break focus", 500, 420),
        (ID_DESTROY_TARGET, "5. Destroy target", 20, 452),
        (ID_RECREATE_TARGET, "6. Recreate target", 180, 452),
        (ID_REPLAY, "7. Replay recovery", 340, 452),
        (ID_TAKE_RECOVERY, "8. Take recovery", 500, 452),
    ];
    for (id, label, x, y) in labels {
        child(
            main,
            instance,
            "BUTTON",
            label,
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0),
            WINDOW_EX_STYLE(0),
            id,
            x,
            y,
            150,
            26,
        )?;
    }

    // Floating tool window: no-activate, tool, topmost, owned by the main
    // window. Created HIDDEN and shown only after the first capture
    // (requirement 1), and only ever via SetWindowPos(SWP_NOACTIVATE)
    // (requirement 5) — a WS_VISIBLE popup activates at creation even with
    // WS_EX_NOACTIVATE.
    let tool_w = wide("injection lab status (no-activate overlay)");
    // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class was registered by this module; no create parameter is passed.
    let tool = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            pcwstr(&class_tool_name()),
            pcwstr(&tool_w),
            WS_POPUP,
            20,
            20,
            320,
            140,
            Some(main), // owned popup: cannot steal focus from its owner
            None,
            Some(instance),
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW(tool): {e}"))?;
    let tool_label = child(
        tool,
        instance,
        "STATIC",
        "overlay (status)",
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0),
        WINDOW_EX_STYLE(0),
        300,
        8,
        8,
        300,
        120,
    )?;

    let mut lab = Lab {
        windows: LabWindows {
            main,
            target_edit,
            text_edit,
            status_edit,
            tool,
            tool_label,
            instance,
        },
        injector: Injector::new(Win32Platform::new(), config_of(Strategy::Auto)),
        target: None,
    };
    lab.refresh_tool();
    // SAFETY: timer on our own window, no callback; nothing is borrowed.
    let _ = unsafe { SetTimer(Some(main), TIMER_TOOL_REFRESH, 500, None) };

    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a live local MSG the call fills; no other pointers.
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !got.as_bool() {
            break;
        }
        if msg.message == WM_COMMAND {
            lab.on_command(msg.wParam.0 & 0xFFFF);
            continue;
        }
        if msg.message == WM_TIMER {
            lab.refresh_tool();
            continue;
        }
        // SAFETY: `msg` is the MSG just filled by GetMessageW/PeekMessageW on this thread.
        let _ = unsafe { TranslateMessage(&msg) };
        // SAFETY: `msg` is the MSG just filled by GetMessageW/PeekMessageW on this thread.
        unsafe { DispatchMessageW(&msg) };
    }
    Ok(())
}

fn class_tool_name() -> Vec<u16> {
    wide("sones_injection_lab_tool")
}
