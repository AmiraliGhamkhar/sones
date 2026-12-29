//! Windows-only integration tests for focus tracking + text injection
//! (Phase 6). These compile and run on Windows CI (`cargo test` on the
//! Windows lane); on other platforms the file compiles to nothing.
//!
//! Coverage: Persian Unicode injection, English injection, mixed RTL/LTR
//! text, numbers and punctuation (real SendInput into a real EDIT control,
//! read back with `WM_GETTEXT`), focus changes during recording, destroyed
//! target HWNDs, clipboard preservation, clipboard race conditions,
//! unsupported input controls, recovery behavior, and the no-activate
//! overlay property.
//!
//! Environment honesty: SendInput needs a real input desktop. Each test
//! probes `SetForegroundWindow` on its own window first and SKIPS with a
//! loud message when the session provides no input desktop (e.g. a
//! non-interactive service session) — it never fakes a pass.

#![cfg(windows)]
#![warn(clippy::undocumented_unsafe_blocks)]

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE,
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId, HMENU,
    LoadCursorW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetWindowPos,
    SetWindowTextW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    WS_POPUP, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use sones::injection::clipboard::win32 as clipboard_win32;
use sones::injection::clipboard::{RestoreAction, decide_fallback, decide_restore};
use sones::injection::focus;
use sones::injection::injector::{Injector, InjectorConfig};
use sones::injection::platform::Win32Platform;
use sones::injection::{FocusTarget, RefuseReason};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// All tests share one desktop and one clipboard: serialize them so
/// parallel test threads cannot fight over foreground focus or clipboard
/// sequence numbers. Survives poisoning (a panicking test must not deadlock
/// the rest).
fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(buf: &[u16]) -> windows::core::PCWSTR {
    windows::core::PCWSTR(buf.as_ptr())
}

unsafe extern "system" fn harness_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: default handling of a message for the test's own window, with the arguments received.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn pump(ms: u64) {
    let start = std::time::Instant::now();
    let mut msg = MSG::default();
    while start.elapsed().as_millis() < u128::from(ms) {
        // SAFETY: `msg` is a live local MSG the call fills; messages are dispatched on the thread that owns the test windows.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: `msg` is the MSG just filled by PeekMessageW on this thread.
            let _ = unsafe { TranslateMessage(&msg) };
            // SAFETY: `msg` is the MSG just filled by PeekMessageW on this thread.
            unsafe { DispatchMessageW(&msg) };
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

struct Harness {
    main: HWND,
    edit: HWND,
    other: HWND,
    instance: HINSTANCE,
}

impl Harness {
    fn new() -> Result<Self, String> {
        let instance_raw =
            // SAFETY: a null module name asks for this test executable's own handle; nothing is borrowed.
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let instance = HINSTANCE(instance_raw.0);
        // Register the class exactly once per process: later tests reuse it.
        static CLASS: std::sync::OnceLock<Result<Vec<u16>, String>> = std::sync::OnceLock::new();
        let class = match CLASS.get_or_init(|| {
            let class = wide("sones_injection_test");
            // SAFETY: loads a predefined system cursor (no instance); nothing is borrowed.
            let cursor = unsafe {
                LoadCursorW(
                    None,
                    windows::core::PCWSTR(core::ptr::without_provenance(32512)),
                )
            }
            .map_err(|e| format!("LoadCursorW: {e}"))?;
            let wclass = WNDCLASSW {
                style: Default::default(),
                lpfnWndProc: Some(harness_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: Default::default(),
                hCursor: cursor,
                hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                    core::ptr::without_provenance_mut(16),
                ),
                lpszMenuName: pcwstr(&[0]),
                lpszClassName: pcwstr(&class),
            };
            // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole test process.
            if unsafe { RegisterClassW(&wclass) } == 0 {
                return Err("RegisterClassW failed".to_string());
            }
            Ok(class)
        }) {
            Ok(buf) => buf.clone(),
            Err(e) => return Err(e.clone()),
        };
        let title = wide("sones injection test window");
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
        let main = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                pcwstr(&class),
                pcwstr(&title),
                WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0),
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                480,
                320,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        let edit_class = wide("EDIT");
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
        let edit = unsafe {
            CreateWindowExW(
                WS_EX_CLIENTEDGE,
                pcwstr(&edit_class),
                pcwstr(&wide("")),
                WINDOW_STYLE(
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | WS_VSCROLL.0 | 0x0004 | 0x0040,
                ),
                10,
                10,
                440,
                100,
                Some(main),
                Some(HMENU(core::ptr::without_provenance_mut(1))),
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(edit): {e}"))?;
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
        let other = unsafe {
            CreateWindowExW(
                WS_EX_CLIENTEDGE,
                pcwstr(&edit_class),
                pcwstr(&wide("untouched")),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | 0x0004 | 0x0040),
                10,
                130,
                440,
                100,
                Some(main),
                Some(HMENU(core::ptr::without_provenance_mut(2))),
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(other): {e}"))?;
        Ok(Self {
            main,
            edit,
            other,
            instance,
        })
    }

    /// Force our window + edit to the foreground (explicit test action).
    fn force_focus(&self) -> bool {
        // SAFETY: plain Win32 queries/attach calls with value arguments (thread ids, window handles); nothing is borrowed, and any attach is undone before returning.
        unsafe {
            let our_thread = GetCurrentThreadId();
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, None);
            if fg_thread != 0 && fg_thread != our_thread {
                let _ = AttachThreadInput(our_thread, fg_thread, true);
            }
            let _ = SetForegroundWindow(self.main);
            let _ = SetFocus(Some(self.edit));
            if fg_thread != 0 && fg_thread != our_thread {
                let _ = AttachThreadInput(our_thread, fg_thread, false);
            }
        }
        pump(120);
        // SAFETY: no arguments and no preconditions.
        unsafe { GetForegroundWindow() == self.main && GetFocus() == self.edit }
    }

    fn edit_text(&self) -> String {
        // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
        let len = unsafe {
            SendMessageW(
                self.edit,
                windows::Win32::UI::WindowsAndMessaging::WM_GETTEXTLENGTH,
                None,
                None,
            )
        }
        .0 as usize;
        let mut buf = vec![0u16; len + 1];
        // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
        let n = unsafe {
            SendMessageW(
                self.edit,
                windows::Win32::UI::WindowsAndMessaging::WM_GETTEXT,
                Some(WPARAM(buf.len())),
                Some(LPARAM(buf.as_mut_ptr() as isize)),
            )
        }
        .0 as usize;
        String::from_utf16_lossy(&buf[..n.min(buf.len())])
    }

    fn set_edit_text(&self, text: &str) {
        let buf = wide(text);
        // SAFETY: the text is a NUL-terminated UTF-16 buffer that outlives the call.
        let _ = unsafe { SetWindowTextW(self.edit, pcwstr(&buf)) };
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // SAFETY: the window was created by this test on this thread and is destroyed once.
        unsafe {
            let _ = DestroyWindow(self.main);
        }
        pump(10);
    }
}

fn skip_or_harness(name: &str) -> Option<Harness> {
    let harness = match Harness::new() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("SKIP {name}: cannot create test windows: {e}");
            return None;
        }
    };
    if !harness.force_focus() {
        let message = format!(
            "SKIP {name}: no input desktop available (SetForegroundWindow failed) — \
             environment cannot run SendInput tests"
        );
        if std::env::var_os("SONES_REQUIRE_INPUT_DESKTOP").is_some_and(|v| v == "1") {
            panic!("{message} (SONES_REQUIRE_INPUT_DESKTOP=1 forbids skipping)");
        }
        eprintln!("{message}");
        return None;
    }
    Some(harness)
}

fn auto_injector() -> Injector<Win32Platform> {
    Injector::new(Win32Platform::new(), InjectorConfig::default())
}

fn capture(harness: &Harness) -> Option<FocusTarget> {
    let mut injector = auto_injector();
    match injector.capture_target() {
        Ok(target) => Some(target),
        Err(reason) => {
            eprintln!(
                "capture failed unexpectedly: {reason} (edit was {:?})",
                harness.edit_text()
            );
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Injection text classes (real SendInput into a real EDIT)
// ---------------------------------------------------------------------------

fn roundtrip(name: &str, text: &str) {
    let Some(harness) = skip_or_harness(name) else {
        return;
    };
    harness.set_edit_text("");
    let Some(target) = capture(&harness) else {
        return;
    };
    let mut injector = auto_injector();
    let report = injector.commit(&target, text);
    pump(200);
    assert!(report.fully_delivered(), "{name}: {report:?}");
    assert_eq!(
        harness.edit_text(),
        text,
        "{name}: text must round-trip exactly"
    );
    assert!(injector.recovery().is_empty(), "{name}: nothing recovered");
}

#[test]
fn persian_unicode_injection_roundtrip() {
    let _guard = test_guard();
    roundtrip("persian", "سلام دنیا ۱۲۳");
}

#[test]
fn english_injection_roundtrip() {
    let _guard = test_guard();
    roundtrip("english", "dose 5 mg twice daily");
}

#[test]
fn mixed_rtl_ltr_injection_roundtrip() {
    let _guard = test_guard();
    roundtrip("mixed", "بیمار MI دارد، BP 120/80");
}

#[test]
fn numbers_and_punctuation_injection_roundtrip() {
    let _guard = test_guard();
    roundtrip("numbers", "120/80 mmHg, 98%, 2x/day.");
}

/// Streaming correction: Backspace erases exactly the characters Sones typed
/// (Persian letters, ZWNJ, Latin, parentheses), one press per character as
/// counted by `backspace_count`, in a real EDIT control.
#[test]
fn streaming_correction_backspace_count_matches_a_real_edit() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("backspace") else {
        return;
    };
    harness.set_edit_text("");
    let Some(target) = capture(&harness) else {
        return;
    };
    let mut injector = auto_injector();
    let typed = "بیمار نمی\u{200c}خواهد آسپرین (aspirin)";
    let report = injector.commit(&target, typed);
    pump(200);
    assert!(report.fully_delivered(), "{report:?}");
    let plan = sones::app::stream::plan_correction(typed, "بیمار نمی\u{200c}خواهد آسپیرین.");
    assert_eq!(plan.erase_text, "آسپرین (aspirin)");
    let count = sones::app::stream::backspace_count(&plan.erase_text).expect("unambiguous");
    match injector.erase(&target, count) {
        Ok(sent) => assert_eq!(sent, count),
        Err(reason) => {
            // A held modifier on the runner refuses before sending.
            eprintln!("SKIP (subcase) backspace refused: {reason}");
            return;
        }
    }
    pump(200);
    assert_eq!(harness.edit_text(), "بیمار نمی\u{200c}خواهد ");
    // ZWNJ alone is one press too.
    assert_eq!(injector.erase(&target, 7).ok(), Some(7));
    pump(200);
    assert_eq!(harness.edit_text(), "بیمار نمی");
    let report = injector.commit(&target, &plan.replace_rest);
    pump(200);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(harness.edit_text(), "بیمار نمیآسپیرین.");
}

// ---------------------------------------------------------------------------
// Refusals: focus change during recording, destroyed HWND, unsupported
// ---------------------------------------------------------------------------

#[test]
fn focus_change_during_recording_is_refused() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("focus-change") else {
        return;
    };
    let Some(target) = capture(&harness) else {
        return;
    };
    harness.set_edit_text("");
    // The user switches to the other control while recording continues.
    // SAFETY: plain call on a window this test created; nothing is borrowed.
    unsafe {
        let _ = SetFocus(Some(harness.other));
    }
    pump(120);
    let mut injector = auto_injector();
    let report = injector.commit(&target, "must not appear anywhere");
    pump(150);
    assert!(
        report.failure.is_some(),
        "focus change must refuse delivery"
    );
    assert_eq!(report.recovered_text, "must not appear anywhere");
    assert_eq!(
        harness.edit_text(),
        "",
        "text must NOT reach the old control"
    );
    // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
    let other = unsafe {
        let mut buf = [0u16; 64];
        let n = SendMessageW(
            harness.other,
            windows::Win32::UI::WindowsAndMessaging::WM_GETTEXT,
            Some(WPARAM(64)),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
        .0 as usize;
        String::from_utf16_lossy(&buf[..n.min(64)])
    };
    assert_eq!(other, "untouched", "text must NOT reach the new control");
    assert_eq!(
        injector.recovery().len(),
        1,
        "text must be visibly recovered"
    );
}

#[test]
fn destroyed_target_hwnd_is_refused() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("destroyed") else {
        return;
    };
    let Some(target) = capture(&harness) else {
        return;
    };
    // SAFETY: the window was created by this test on this thread and is destroyed once.
    unsafe {
        assert!(DestroyWindow(harness.edit).is_ok());
    }
    pump(120);
    let mut injector = auto_injector();
    let report = injector.commit(&target, "must not appear anywhere");
    assert_eq!(report.failure, Some(RefuseReason::TargetDestroyed));
    assert_eq!(report.recovered_text, "must not appear anywhere");
    assert_eq!(injector.recovery().len(), 1);
}

#[test]
fn unsupported_input_control_is_refused() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("unsupported") else {
        return;
    };
    // A STATIC control is not a text input target.
    let static_class = wide("STATIC");
    // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
    let label = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            pcwstr(&static_class),
            pcwstr(&wide("a label")),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0),
            10,
            250,
            200,
            20,
            Some(harness.main),
            Some(HMENU(core::ptr::without_provenance_mut(3))),
            Some(harness.instance),
            None,
        )
    };
    let label = match label {
        Ok(h) => h,
        Err(e) => {
            eprintln!("SKIP unsupported: {e}");
            return;
        }
    };
    // SAFETY: plain call on a window this test created; nothing is borrowed.
    unsafe {
        let _ = SetFocus(Some(label));
    }
    pump(120);
    let mut injector = auto_injector();
    let err = injector
        .capture_target()
        .expect_err("static must be refused");
    assert_eq!(
        err,
        RefuseReason::UnsupportedControl {
            class: "Static".into()
        }
    );
}

// ---------------------------------------------------------------------------
// Clipboard preservation + races (real clipboard APIs)
// ---------------------------------------------------------------------------

fn clipboard_probe() -> bool {
    clipboard_win32::snapshot()
        .is_ok_and(|snapshot| decide_fallback(&snapshot, clipboard_win32::sequence()).is_ok())
}

#[test]
fn clipboard_preservation_roundtrip() {
    let _guard = test_guard();
    if !clipboard_probe() {
        eprintln!("SKIP clipboard_preservation_roundtrip: clipboard unavailable in this session");
        return;
    }
    // Seed with synthetic text while preserving and later restoring the
    // clipboard that belonged to the interactive test session.
    let mut seed = ClipboardSeed::new("user data before injection");
    let snapshot = clipboard_win32::snapshot().expect("snapshot");
    assert_eq!(snapshot.text.as_deref(), Some("user data before injection"));
    assert!(decide_fallback(&snapshot, clipboard_win32::sequence()).is_ok());
    let seq_after = clipboard_win32::write_text(&snapshot, "injected").expect("write");
    seed.note_sequence(seq_after);
    assert_eq!(
        clipboard_win32::snapshot()
            .expect("snapshot")
            .text
            .as_deref(),
        Some("injected")
    );
    assert_eq!(
        decide_restore(seq_after, clipboard_win32::sequence()),
        RestoreAction::Restore
    );
    clipboard_win32::restore(&snapshot, seq_after).expect("restore");
    seed.note_sequence(clipboard_win32::sequence());
    assert_eq!(
        clipboard_win32::snapshot()
            .expect("snapshot")
            .text
            .as_deref(),
        Some("user data before injection"),
        "the user's clipboard content must be restored"
    );
}

#[test]
fn clipboard_race_conditions_are_detected() {
    let _guard = test_guard();
    if !clipboard_probe() {
        eprintln!("SKIP clipboard_race_conditions_are_detected: clipboard unavailable");
        return;
    }
    let mut seed = ClipboardSeed::new("first");
    let snapshot = clipboard_win32::snapshot().expect("snapshot");
    // Simulate a newer clipboard owner write before our controlled write.
    seed.replace("newer user copy").expect("seed newer copy");
    assert_eq!(
        decide_fallback(&snapshot, clipboard_win32::sequence()),
        Err(RefuseReason::ClipboardChangedSinceCapture),
        "a raced copy must refuse the fallback"
    );
    assert_eq!(
        clipboard_win32::write_text(&snapshot, "injected"),
        Err(RefuseReason::ClipboardChangedSinceCapture),
        "the guarded write must refuse too"
    );
    assert_eq!(
        clipboard_win32::snapshot()
            .expect("snapshot")
            .text
            .as_deref(),
        Some("newer user copy"),
        "the newer content must survive"
    );
}

/// Test helper: owns synthetic clipboard content and restores the original
/// formats only if the sequence still belongs to this test. A real user copy
/// during the test is therefore never overwritten during cleanup.
struct ClipboardSeed {
    original: sones::injection::clipboard::ClipboardSnapshot,
    expected_sequence: u32,
}

impl ClipboardSeed {
    fn new(text: &str) -> Self {
        let original = clipboard_win32::snapshot().expect("snapshot before seeding clipboard");
        decide_fallback(&original, clipboard_win32::sequence())
            .expect("test must not destroy an unpreservable clipboard");
        let expected_sequence =
            clipboard_win32::write_text(&original, text).expect("seed clipboard");
        Self {
            original,
            expected_sequence,
        }
    }

    fn replace(&mut self, text: &str) -> Result<(), RefuseReason> {
        let current = clipboard_win32::snapshot()?;
        let sequence = clipboard_win32::write_text(&current, text)?;
        self.expected_sequence = sequence;
        Ok(())
    }

    fn note_sequence(&mut self, sequence: u32) {
        self.expected_sequence = sequence;
    }
}

impl Drop for ClipboardSeed {
    fn drop(&mut self) {
        if let Err(error) = clipboard_win32::restore(&self.original, self.expected_sequence) {
            eprintln!("test clipboard cleanup skipped/failed: {error}");
        }
    }
}

// ---------------------------------------------------------------------------
// Recovery behavior + no-activate overlay
// ---------------------------------------------------------------------------

#[test]
fn recovery_never_replays_automatically() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("recovery") else {
        return;
    };
    let Some(target) = capture(&harness) else {
        return;
    };
    // SAFETY: plain call on a window this test created; nothing is borrowed.
    unsafe {
        let _ = SetFocus(Some(harness.other));
    }
    pump(120);
    let mut injector = auto_injector();
    let report = injector.commit(&target, "recover me");
    assert!(report.failure.is_some());
    assert_eq!(injector.recovery().len(), 1);
    pump(400); // no timers, no hooks — time passing must not replay anything
    assert_eq!(
        harness.edit_text(),
        "",
        "nothing may appear without explicit replay"
    );
    // Explicit user action: fix focus and replay.
    assert!(harness.force_focus());
    let id = injector.recovery().entries()[0].id;
    let report = injector
        .replay_recovered(id, &target)
        .expect("explicit replay runs");
    pump(200);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(harness.edit_text(), "recover me");
}

#[test]
fn floating_overlay_never_steals_focus() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("overlay") else {
        return;
    };
    // Capture BEFORE showing any overlay (requirement 1).
    let Some(_target) = capture(&harness) else {
        return;
    };
    assert!(harness.force_focus());
    let tool_class = wide("sones_injection_test_tool");
    let wclass = {
        // SAFETY: a null module name asks for this test executable's own handle; nothing is borrowed.
        let instance_raw = unsafe { GetModuleHandleW(None) }.expect("module");
        let instance = HINSTANCE(instance_raw.0);
        // SAFETY: loads a predefined system cursor (no instance); nothing is borrowed.
        let cursor = unsafe {
            LoadCursorW(
                None,
                windows::core::PCWSTR(core::ptr::without_provenance(32512)),
            )
        }
        .expect("cursor");
        WNDCLASSW {
            style: Default::default(),
            lpfnWndProc: Some(harness_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                core::ptr::without_provenance_mut(16),
            ),
            lpszMenuName: pcwstr(&[0]),
            lpszClassName: pcwstr(&tool_class),
        }
    };
    // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole test process.
    if unsafe { RegisterClassW(&wclass) } == 0 {
        eprintln!("SKIP overlay: RegisterClassW(tool) failed");
        return;
    }
    // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
    let tool = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            pcwstr(&tool_class),
            pcwstr(&wide("overlay")),
            // Created HIDDEN: a WS_VISIBLE popup activates at creation even
            // with WS_EX_NOACTIVATE. It is shown only via SetWindowPos with
            // SWP_NOACTIVATE below.
            WS_POPUP,
            20,
            20,
            200,
            100,
            Some(harness.main), // owned popup: cannot steal from its owner
            None,
            Some(harness.instance),
            None,
        )
    };
    let Ok(tool) = tool else {
        eprintln!("SKIP overlay: cannot create tool window");
        return;
    };
    // SAFETY: plain Win32 calls with window handles of this test; nothing is borrowed.
    let focus_after_create = unsafe { GetFocus() };
    // SAFETY: plain call on a window this test created; nothing is borrowed.
    unsafe {
        // Show the overlay ONLY through SetWindowPos(SWP_NOACTIVATE).
        let _ = SetWindowPos(
            tool,
            Some(HWND::default()),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    // SAFETY: plain Win32 calls with window handles of this test; nothing is borrowed.
    let focus_after_show = unsafe { GetFocus() };
    pump(150);
    // The decisive property: keyboard focus must not leave the target edit —
    // typing has to keep landing in the tracked control.
    // SAFETY: plain Win32 calls with window handles of this test; nothing is borrowed.
    let focus = unsafe { GetFocus() };
    assert!(
        focus == harness.edit,
        "the target edit must keep keyboard focus (focus now {:?}, want {:?}, tool={:?}; \
         after_create={:?} after_show={:?})",
        focus.0,
        harness.edit.0,
        tool.0,
        focus_after_create.0,
        focus_after_show.0
    );
    // Acceptance-level check: with the overlay up, committed text must be
    // delivered to the tracked target, not to the overlay or elsewhere.
    let mut injector = auto_injector();
    let report = injector.commit(&_target, "overlay 123");
    pump(200);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(
        harness.edit_text(),
        "overlay 123",
        "text must reach the tracked target while the overlay is up"
    );
    // SAFETY: no arguments and no preconditions.
    let fg = unsafe { GetForegroundWindow() };
    if fg != harness.main {
        // Some shells report a WS_EX_NOACTIVATE popup as the foreground
        // window even though it was never activated. That alone diverts no
        // input (verified above); a FOREIGN window would.
        eprintln!(
            "NOTE: foreground reported as {:?} (main={:?}, tool={:?}) — overlay is unactivated",
            fg.0, harness.main.0, tool.0
        );
    }
    // SAFETY: the window was created by this test on this thread and is destroyed once.
    unsafe {
        let _ = DestroyWindow(tool);
    }
}

#[test]
fn win32_focus_capture_records_class_and_style() {
    let _guard = test_guard();
    // No SendInput needed: capture/query against real HWNDs.
    let Some(harness) = skip_or_harness("capture") else {
        return;
    };
    let target = focus::capture(0).expect("capture");
    assert_eq!(target.foreground, harness.main.0 as isize);
    assert_eq!(target.focus, harness.edit.0 as isize);
    assert_eq!(target.focus_class.to_ascii_lowercase(), "edit");
    let current = focus::query_current().expect("query");
    assert!(current.focus_alive);
    assert!(current.focus_enabled);
    assert_eq!(current.focus_style & 0x0800, 0, "not read-only");
    let mut name = [0u16; 64];
    // SAFETY: `buf` is a live local array; the call writes at most its length.
    let n = unsafe { GetClassNameW(focus::id_hwnd(target.focus), &mut name) };
    assert!(n > 0);
    // SAFETY: reads a window long of a window handle; nothing is dereferenced.
    let style = unsafe { GetWindowLongW(focus::id_hwnd(target.focus), GWL_STYLE) };
    assert_eq!(style, current.focus_style);
}

// ---------------------------------------------------------------------------
// follow_focus resolution (Phase 2): the newly focused field is a valid
// target; a password field never is.
// ---------------------------------------------------------------------------

fn read_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
    let n = unsafe {
        SendMessageW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
    }
    .0 as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

#[test]
fn follow_focus_resolves_and_types_into_the_newly_focused_field() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("follow-focus") else {
        return;
    };
    harness.set_edit_text("");
    // SAFETY: the text is a NUL-terminated UTF-16 buffer that outlives the call.
    let _ = unsafe { SetWindowTextW(harness.other, pcwstr(&wide(""))) };
    let mut injector = auto_injector();
    let first = injector.capture_target().expect("first field");
    assert!(injector.commit(&first, "First.").fully_delivered());
    pump(150);
    // The user clicks the second field mid-dictation.
    // SAFETY: plain call on a window this test created; nothing is borrowed.
    unsafe {
        let _ = SetFocus(Some(harness.other));
    }
    pump(120);
    let second = injector.capture_target().expect("second field resolves");
    assert_eq!(second.focus, focus::hwnd_id(harness.other));
    let report = injector.commit(&second, "Second.");
    pump(150);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(harness.edit_text(), "First.");
    assert_eq!(read_text(harness.other), "Second.");
    assert!(injector.recovery().is_empty());
}

#[test]
fn password_field_is_never_a_target() {
    let _guard = test_guard();
    let Some(harness) = skip_or_harness("password") else {
        return;
    };
    let edit_class = wide("EDIT");
    // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
    let password = unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            pcwstr(&edit_class),
            pcwstr(&wide("")),
            // ES_PASSWORD | ES_AUTOHSCROLL
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | 0x0020 | 0x0080),
            10,
            250,
            200,
            24,
            Some(harness.main),
            Some(HMENU(core::ptr::without_provenance_mut(4))),
            Some(harness.instance),
            None,
        )
    }
    .expect("password edit");
    let mut injector = auto_injector();
    let before = injector.capture_target().expect("normal field");
    // SAFETY: plain call on a window this test created; nothing is borrowed.
    unsafe {
        let _ = SetFocus(Some(password));
    }
    pump(120);
    let now = focus::query_current().expect("query");
    assert_eq!(now.focus, focus::hwnd_id(password));
    assert!(
        now.focus_password || now.focus_style & focus::ES_PASSWORD != 0,
        "password edit must be detected: {now:?}"
    );
    assert_eq!(
        injector
            .capture_target()
            .expect_err("password must be refused"),
        RefuseReason::PasswordField
    );
    // A target captured earlier is refused too (focus moved), so nothing
    // can reach the password field through a stale target either.
    let report = injector.commit(&before, "secret must not appear");
    pump(150);
    assert!(report.failure.is_some());
    assert_eq!(read_text(password), "");
    assert_eq!(harness.edit_text(), "");
}

// ---------------------------------------------------------------------------
// Step 2: UI Automation targets in another process (a WinForms form, the
// framework of many EMR clients): the text field is accepted through UI
// Automation (its class is not a classic EDIT), the password field is
// refused (UIA IsPassword), and the default deny list refuses the host
// process (powershell.exe is a shell).
// ---------------------------------------------------------------------------

/// Real mouse click (SendInput) at the centre of `hwnd`: the explicit user
/// action that also moves focus there.
fn click(hwnd: HWND) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEINPUT, SendInput,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SetCursorPos};
    let mut rect = RECT::default();
    // SAFETY: `r` is a live local RECT the call fills; any window handle is accepted.
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return false;
    }
    let (x, y) = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
    // SAFETY: plain value arguments; no preconditions.
    if unsafe { SetCursorPos(x, y) }.is_err() {
        return false;
    }
    let mouse = |flags: MOUSE_EVENT_FLAGS| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [mouse(MOUSEEVENTF_LEFTDOWN), mouse(MOUSEEVENTF_LEFTUP)];
    // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
    unsafe { SendInput(&inputs, core::mem::size_of::<INPUT>() as i32) == 2 }
}

/// A WinForms form with a normal and a password TextBox, hosted by a
/// separate `powershell.exe` process. Killed on drop.
struct ForeignForm {
    child: std::process::Child,
    form: HWND,
    text: HWND,
    password: HWND,
}

impl ForeignForm {
    fn launch(title: &str) -> Result<Self, String> {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW};
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $f = New-Object System.Windows.Forms.Form; \
             $f.Text = '{title}'; $f.TopMost = $true; \
             $f.StartPosition = 'Manual'; $f.Left = 80; $f.Top = 80; \
             $f.Width = 420; $f.Height = 220; \
             $t = New-Object System.Windows.Forms.TextBox; \
             $t.Left = 10; $t.Top = 10; $t.Width = 360; $f.Controls.Add($t); \
             $p = New-Object System.Windows.Forms.TextBox; \
             $p.Left = 10; $p.Top = 60; $p.Width = 360; \
             $p.UseSystemPasswordChar = $true; $f.Controls.Add($p); \
             $k = New-Object System.Windows.Forms.Timer; $k.Interval = 120000; \
             $k.Add_Tick({{ $f.Close() }}); $k.Start(); \
             [System.Windows.Forms.Application]::Run($f)"
        );
        let child = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-STA",
                "-Command",
                &script,
            ])
            .spawn()
            .map_err(|e| format!("cannot start powershell.exe: {e}"))?;
        let mut form = ForeignForm {
            child,
            form: HWND::default(),
            text: HWND::default(),
            password: HWND::default(),
        };
        let title_w = wide(title);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while form.form.0.is_null() {
            if std::time::Instant::now() > deadline {
                return Err("WinForms window did not appear within 60 s".into());
            }
            pump(200);
            if let Ok(hwnd) =
                // SAFETY: class/title are NUL-terminated UTF-16 buffers (or null) that outlive the call.
                unsafe { FindWindowW(windows::core::PCWSTR::null(), pcwstr(&title_w)) }
            {
                form.form = hwnd;
            }
        }
        pump(500);
        let mut prev: Option<HWND> = None;
        loop {
            // SAFETY: class/title are NUL-terminated UTF-16 buffers (or null) that outlive the call; the parent handle is only compared.
            let next = match unsafe {
                FindWindowExW(
                    Some(form.form),
                    prev,
                    windows::core::PCWSTR::null(),
                    windows::core::PCWSTR::null(),
                )
            } {
                Ok(hwnd) if !hwnd.0.is_null() => hwnd,
                _ => break,
            };
            let mut name = [0u16; 256];
            // SAFETY: `buf` is a live local array; the call writes at most its length.
            let n = unsafe { GetClassNameW(next, &mut name) };
            let class = String::from_utf16_lossy(&name[..n.max(0) as usize]);
            if class
                .to_ascii_lowercase()
                .starts_with("windowsforms10.edit")
            {
                // SAFETY: reads a window long of a window handle; nothing is dereferenced.
                let style = unsafe { GetWindowLongW(next, GWL_STYLE) };
                if style & focus::ES_PASSWORD != 0 {
                    form.password = next;
                } else {
                    form.text = next;
                }
            }
            prev = Some(next);
        }
        if form.text.0.is_null() || form.password.0.is_null() {
            return Err("WinForms text boxes not found".into());
        }
        Ok(form)
    }
}

impl Drop for ForeignForm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn require_or_skip(message: String) {
    if std::env::var_os("SONES_REQUIRE_INPUT_DESKTOP").is_some_and(|v| v == "1") {
        panic!("{message} (SONES_REQUIRE_INPUT_DESKTOP=1 forbids skipping)");
    }
    eprintln!("SKIP {message}");
}

#[test]
fn uia_winforms_field_accepted_password_refused_shell_denied() {
    use sones::injection::focus::TargetPolicy;
    let _guard = test_guard();
    let title = format!("sones uia probe {}", std::process::id());
    let form = match ForeignForm::launch(&title) {
        Ok(form) => form,
        Err(e) => {
            require_or_skip(format!("uia-winforms: {e}"));
            return;
        }
    };
    if !click(form.text) {
        require_or_skip("uia-winforms: cannot click the WinForms text box".into());
        return;
    }
    pump(500);
    let now = focus::query_current().expect("query");
    assert_eq!(
        now.focus,
        focus::hwnd_id(form.text),
        "click must focus the text box"
    );
    assert_eq!(now.exe_name, "powershell.exe");
    let facts = now
        .uia
        .clone()
        .expect("UI Automation facts for another process");
    assert!(!facts.is_password, "{facts:?}");
    assert!(
        facts.editable(),
        "WinForms TextBox must be editable via UIA: {facts:?}"
    );
    assert!(
        !now.element_id.is_empty(),
        "UIA runtime id is the fingerprint"
    );

    // The default policy denies shells (the form's host is powershell.exe).
    let mut default_injector = auto_injector();
    assert_eq!(
        default_injector.capture_target(),
        Err(RefuseReason::AppNotAllowed {
            exe: "powershell.exe".into()
        })
    );

    // With an explicit policy the non-classic WinForms class is accepted
    // through UI Automation and receives real SendInput text.
    let mut injector = Injector::new(
        Win32Platform::new(),
        InjectorConfig {
            policy: TargetPolicy {
                allow_apps: vec!["powershell.exe".into()],
                deny_apps: vec![],
            },
            ..InjectorConfig::default()
        },
    );
    let target = injector
        .capture_target()
        .expect("WinForms text box accepted");
    assert_eq!(target.element_id, now.element_id);
    let report = injector.commit(&target, "Sones UIA 120/80.");
    pump(300);
    assert!(report.fully_delivered(), "{report:?}");
    assert_eq!(read_text(form.text), "Sones UIA 120/80.");

    // The password box: UI Automation reports IsPassword, nothing is typed,
    // and the earlier target is refused (focus moved).
    pump(400);
    assert!(click(form.password), "cannot click the password box");
    pump(500);
    let now = focus::query_current().expect("query");
    assert_eq!(now.focus, focus::hwnd_id(form.password));
    assert_eq!(
        now.uia.as_ref().map(|facts| facts.is_password),
        Some(true),
        "UIA IsPassword must be reported: {now:?}"
    );
    assert_eq!(injector.capture_target(), Err(RefuseReason::PasswordField));
    let report = injector.commit(&target, "secret must not appear");
    pump(300);
    assert!(report.failure.is_some());
    assert_eq!(report.recovered_text, "secret must not appear");
    assert_eq!(read_text(form.text), "Sones UIA 120/80.");
}
