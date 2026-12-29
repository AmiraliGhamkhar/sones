//! Phase 6 Windows end-to-end tests: the whole live dictation path —
//! `ApplicationService` thread, scripted ASR on mock audio, the real text
//! pipeline, the real `Win32Platform` and real `SendInput` — typing into
//! real Win32 controls:
//!
//! * a standard multi-line `EDIT` control (processed Persian sentence,
//!   digits intact, nothing typed twice at Stop);
//! * a RichEdit control (`RICHEDIT50W`, the WordPad-class control from
//!   `Msftedit.dll`);
//! * follow-focus: the first sentence goes to field A, the user moves to
//!   field B, the next sentence goes to B and A is left alone;
//! * password refusal: with a password field focused, nothing is typed
//!   anywhere and the sentence is held for explicit recovery, in both
//!   `follow_focus` and `locked` target modes;
//! * window binding (Step 2): a sentence that was being spoken when the
//!   user clicked into another window is never typed there — it is held in
//!   recovery — and focus moved without a real click is never followed.
//!
//! Focus moves that model "the user clicks a field" are real mouse clicks
//! (`SendInput`), because `follow_focus` only re-binds after real user
//! input.
//!
//! A browser `<textarea>` is not covered here: a headless browser has no
//! focused top-level window for `SendInput`, so it cannot run reliably on
//! CI. It is a manual check (`docs/manual-test-checklist.md`).
//!
//! Like the other Windows tests, every test first proves the session has an
//! input desktop. CI sets `SONES_REQUIRE_INPUT_DESKTOP=1`, so a missing
//! desktop fails there instead of skipping.

#![cfg(all(windows, feature = "cpal"))]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetWindowThreadProcessId, HMENU, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SendMessageW,
    SetForegroundWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_GETTEXT,
    WM_GETTEXTLENGTH, WNDCLASSW, WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPEDWINDOW, WS_TABSTOP,
    WS_VISIBLE,
};

use sones::app::composition::{ApplicationCore, ApplicationService};
use sones::asr::AsrEvent;
use sones::audio::convert::SampleFormat;
use sones::audio::device::{ActiveFormat, DeviceInfo};
use sones::audio::mock::{MockDevice, MockFailures, MockHost, MockTape};
use sones::config::Config;
use sones::dictation::DictationState;
use sones::dictation::fixtures::{ScriptedEngine, word};
use sones::injection::platform::Win32Platform;
use sones::injection::recovery_store::RecoveryStore;
use sones::processing::{NormalizeOptions, Pipeline, TermStyle};
use sones::ui::floating::{UiAction, UiMailbox, UiSnapshot};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// One desktop, one foreground window: serialize the tests.
fn guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(buf: &[u16]) -> windows::core::PCWSTR {
    windows::core::PCWSTR(buf.as_ptr())
}

unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default handling of a message for the test's own window, with the arguments received.
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn pump(ms: u64) {
    let start = Instant::now();
    let mut msg = MSG::default();
    while start.elapsed() < Duration::from_millis(ms) {
        // SAFETY: `msg` is a live local MSG the call fills; messages are dispatched on the thread that owns the test windows.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: `msg` is the MSG just filled by PeekMessageW on this thread.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Pump messages until `done` holds or `ms` elapse; returns `done()`.
fn pump_until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        pump(20);
    }
    done()
}

fn read_text(hwnd: HWND) -> String {
    // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
    let len = unsafe { SendMessageW(hwnd, WM_GETTEXTLENGTH, None, None) }.0 as usize;
    let mut buf = vec![0u16; len + 1];
    // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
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

/// A top-level window with a standard EDIT (A), a second EDIT (B), a
/// RichEdit and a password EDIT.
struct Form {
    main: HWND,
    edit_a: HWND,
    edit_b: HWND,
    rich: Option<HWND>,
    password: HWND,
}

impl Form {
    fn new() -> Result<Self, String> {
        Self::new_at(560, 160)
    }

    /// A form whose top-left corner is at screen position (`x`, `y`).
    fn new_at(x: i32, y: i32) -> Result<Self, String> {
        // SAFETY: a null module name asks for this test executable's own handle; nothing is borrowed.
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW: {e}"))?
            .into();
        static CLASS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let class = wide("sones_e2e_form");
        let registered = *CLASS.get_or_init(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                lpszClassName: pcwstr(&class),
                ..Default::default()
            };
            // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole test process.
            unsafe { RegisterClassW(&wc) != 0 }
        });
        if !registered {
            return Err("RegisterClassW failed".into());
        }
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
        let main = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                pcwstr(&class),
                pcwstr(&wide("sones e2e form")),
                WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0),
                x,
                y,
                520,
                460,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(main): {e}"))?;
        let child = |class: &str, style: u32, y: i32, h: i32, id: usize| {
            let class = wide(class);
            // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
            unsafe {
                CreateWindowExW(
                    WS_EX_CLIENTEDGE,
                    pcwstr(&class),
                    pcwstr(&wide("")),
                    WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | style),
                    10,
                    y,
                    480,
                    h,
                    Some(main),
                    Some(HMENU(core::ptr::without_provenance_mut(id))),
                    Some(instance),
                    None,
                )
            }
        };
        // ES_MULTILINE | ES_AUTOVSCROLL
        let edit_a = child("EDIT", 0x0004 | 0x0040, 10, 90, 1)
            .map_err(|e| format!("CreateWindowExW(edit A): {e}"))?;
        let edit_b = child("EDIT", 0x0004 | 0x0040, 110, 90, 2)
            .map_err(|e| format!("CreateWindowExW(edit B): {e}"))?;
        // The RichEdit 4.1+ control (WordPad's) lives in Msftedit.dll.
        // SAFETY: the library name is a NUL-terminated UTF-16 literal; the module stays loaded for the test process.
        let rich = match unsafe { LoadLibraryW(pcwstr(&wide("Msftedit.dll"))) } {
            Ok(_) => child("RICHEDIT50W", 0x0004 | 0x0040, 210, 90, 3).ok(),
            Err(_) => None,
        };
        // ES_PASSWORD | ES_AUTOHSCROLL
        let password = child("EDIT", 0x0020 | 0x0080, 320, 26, 4)
            .map_err(|e| format!("CreateWindowExW(password): {e}"))?;
        pump(50);
        Ok(Self {
            main,
            edit_a,
            edit_b,
            rich,
            password,
        })
    }

    /// Bring the form to the foreground with keyboard focus on `field`
    /// (explicit test action, like a user click).
    fn focus(&self, field: HWND) -> bool {
        // SAFETY: plain Win32 queries/attach calls with value arguments (thread ids, window handles); nothing is borrowed, and any attach is undone before returning.
        unsafe {
            let ours = GetCurrentThreadId();
            let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            if fg_thread != 0 && fg_thread != ours {
                let _ = AttachThreadInput(ours, fg_thread, true);
            }
            let _ = SetForegroundWindow(self.main);
            let _ = SetFocus(Some(field));
            if fg_thread != 0 && fg_thread != ours {
                let _ = AttachThreadInput(ours, fg_thread, false);
            }
        }
        pump(150);
        self.focused(field)
    }

    fn focused(&self, field: HWND) -> bool {
        // SAFETY: no arguments and no preconditions.
        unsafe { GetForegroundWindow() == self.main && GetFocus() == field }
    }

    /// Click `field` with a real (SendInput) mouse click, as the user
    /// would. Waits first so the click is not mistaken for Sones' own
    /// keystrokes (`OWN_INPUT_SLACK_MS`).
    fn click(&self, field: HWND) -> bool {
        pump(400);
        if !click(field) {
            return false;
        }
        pump(200);
        // SAFETY: plain Win32 calls with window handles of this test; nothing is borrowed.
        unsafe { GetFocus() == field }
    }

    /// Move focus inside the form programmatically (no user input).
    fn move_focus(&self, field: HWND) -> bool {
        // SAFETY: plain call on a window this test created; nothing is borrowed.
        unsafe {
            let _ = SetFocus(Some(field));
        }
        pump(150);
        self.focused(field)
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        // SAFETY: the window was created by this test on this thread and is destroyed once.
        unsafe {
            let _ = DestroyWindow(self.main);
        }
        pump(10);
    }
}

/// Real mouse click (SendInput) at the centre of `hwnd`.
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

fn skip(message: String) {
    if std::env::var_os("SONES_REQUIRE_INPUT_DESKTOP").is_some_and(|v| v == "1") {
        panic!("{message} (SONES_REQUIRE_INPUT_DESKTOP=1 forbids skipping)");
    }
    eprintln!("SKIP {message}");
}

fn form_or_skip(name: &str) -> Option<Form> {
    let form = match Form::new() {
        Ok(form) => form,
        Err(e) => {
            skip(format!("{name}: cannot create test windows: {e}"));
            return None;
        }
    };
    if !form.focus(form.edit_a) {
        skip(format!(
            "{name}: no input desktop (SetForegroundWindow failed)"
        ));
        return None;
    }
    Some(form)
}

// ---------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------

fn mock_host() -> MockHost {
    let mut tape = MockTape::new();
    tape.push_typed(&vec![0.25f32; 24_000]);
    MockHost::new(
        vec![MockDevice {
            info: DeviceInfo {
                name: "Mock Microphone".into(),
                is_default: true,
                default_sample_rate: 48_000,
                max_input_channels: 1,
                default_sample_format: SampleFormat::F32,
                supported: vec![],
            },
            active: ActiveFormat {
                sample_rate: 48_000,
                channels: 1,
                sample_format: SampleFormat::F32,
            },
            tape,
        }],
        MockFailures::default(),
    )
}

/// Words of a sentence, each with a nominal span starting at `offset`
/// seconds. Spans must not repeat across sentences: the controller
/// de-duplicates committed words by (span, text).
fn words(text: &str, offset: f32) -> Vec<sones::asr::Word> {
    text.split_whitespace()
        .enumerate()
        .map(|(i, w)| {
            let start = offset + i as f32 * 0.3;
            word(w, start, start + 0.25)
        })
        .collect()
}

struct Running {
    service: Option<ApplicationService>,
    mailbox: UiMailbox,
    dir: PathBuf,
}

impl Running {
    /// Spawn the real service thread in live mode with the given engine
    /// script: `live` is committed during dictation, `at_stop` by the
    /// engine's final flush.
    fn spawn(name: &str, config: Config, live: &str, at_stop: Option<&str>) -> Self {
        let mut script =
            ScriptedEngine::builder().on_frames(1600, vec![AsrEvent::Committed(words(live, 0.0))]);
        if let Some(text) = at_stop {
            script = script.finish_with(vec![AsrEvent::Committed(words(text, 5.0))]);
        }
        Self::spawn_script(name, config, script.build_factory(&["fa", "en"]))
    }

    /// Spawn the real service thread in live mode with an explicit engine
    /// script.
    fn spawn_script(
        name: &str,
        mut config: Config,
        engine: sones::dictation::EngineFactory,
    ) -> Self {
        let dir = std::env::temp_dir().join(format!("sones-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        config.asr.engine = "null".into();
        config.injection.mode = "live".into();
        let core = ApplicationCore::new(
            config,
            engine,
            sones::asr::model_assets::ModelCapabilities { eou_head: true },
            mock_host(),
            Win32Platform::new(),
            RecoveryStore::in_dir(&dir),
        )
        .expect("application core");
        let (mailbox, actions) = UiMailbox::new(8);
        let service =
            ApplicationService::spawn(core, mailbox.clone(), actions).expect("service thread");
        Self {
            service: Some(service),
            mailbox,
            dir,
        }
    }

    fn post(&self, action: UiAction) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match self.mailbox.post(action.clone()) {
                sones::ui::floating::PostResult::Queued => return,
                sones::ui::floating::PostResult::Busy if Instant::now() < deadline => pump(20),
                other => panic!("posting {action:?} failed: {other:?}"),
            }
        }
    }

    fn snapshot(&self) -> UiSnapshot {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(s) = self.mailbox.try_snapshot() {
                return s;
            }
            assert!(Instant::now() < deadline, "snapshot unavailable");
            pump(5);
        }
    }

    /// Stop and wait for the episode to finish.
    fn stop(&self) {
        self.post(UiAction::Stop);
        assert!(
            pump_until(10_000, || self.snapshot().state == DictationState::Stopped),
            "episode did not stop: {:?}",
            self.snapshot().state
        );
        pump(300);
    }

    fn recovery(&self) -> Vec<String> {
        RecoveryStore::in_dir(&self.dir)
            .review()
            .unwrap_or_default()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            service.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Live injection into a standard EDIT: the processed Persian sentence
/// (terminology + formatting) is typed while dictation runs, the numbers
/// arrive digit for digit, and Stop types nothing again.
#[test]
fn live_sentence_reaches_standard_edit_processed_and_once() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e edit") else {
        return;
    };
    let spoken = "ضربان قلب ۹۶ بار در دقیقه و فشار خون 120/80mmHg است.";
    let mut config = Config::default();
    config.processing.enabled = true;
    // The same pipeline the application builds from this config.
    let expected = Pipeline::new(
        NormalizeOptions {
            digits: config.processing.digit_style(),
        },
        config.processing.enable_context_dependent_terms,
    )
    .unwrap()
    .with_remove_fillers(config.processing.remove_fillers)
    .with_term_style(TermStyle::from_config(&config.processing.term_style))
    .process(spoken)
    .text;
    // Default term style "replace": the English term alone, in the vital-sign
    // notation of the nursing form.
    assert!(expected.contains("HR 96"), "pipeline: {expected:?}");
    assert!(!expected.contains("(HR)"), "pipeline: {expected:?}");
    assert!(expected.contains("120/80 mmHg"), "pipeline: {expected:?}");

    let run = Running::spawn("e2e-edit", config, spoken, None);
    assert!(form.focused(form.edit_a));
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || read_text(form.edit_a).trim() == expected.trim()),
        "live sentence not typed: field {:?}, expected {expected:?}",
        read_text(form.edit_a)
    );
    assert!(form.focused(form.edit_a), "dictation moved focus");
    run.stop();
    let typed = read_text(form.edit_a);
    assert_eq!(
        typed.trim(),
        expected.trim(),
        "Stop typed the sentence again"
    );
    assert_eq!(digits(&typed), "9612080", "digits changed: {typed:?}");
    assert_eq!(read_text(form.edit_b), "", "other field touched");
    assert!(run.recovery().is_empty(), "nothing goes to recovery");
}

/// Live injection into a RichEdit (RICHEDIT50W, WordPad's control).
#[test]
fn live_sentence_reaches_richedit_control() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e richedit") else {
        return;
    };
    let Some(rich) = form.rich else {
        skip("e2e richedit: Msftedit.dll / RICHEDIT50W unavailable".into());
        return;
    };
    if !form.focus(rich) {
        skip("e2e richedit: cannot focus the RichEdit control".into());
        return;
    }
    let spoken = "Aspirin 81 mg daily, no bleeding.";
    let mut config = Config::default();
    config.processing.enabled = false;
    let run = Running::spawn("e2e-rich", config, spoken, None);
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || read_text(rich).trim() == spoken),
        "live sentence not typed into RichEdit: {:?}",
        read_text(rich)
    );
    assert!(form.focused(rich), "dictation moved focus");
    run.stop();
    assert_eq!(read_text(rich).trim(), spoken, "Stop typed it again");
    assert_eq!(read_text(form.edit_a), "", "other field touched");
    assert!(run.recovery().is_empty());
}

/// follow_focus: sentence 1 goes to field A; the user moves to field B;
/// the sentence finalized at Stop goes to B, and A keeps only sentence 1.
#[test]
fn follow_focus_moves_live_text_between_two_fields() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e follow-focus") else {
        return;
    };
    let mut config = Config::default();
    config.processing.enabled = false;
    config.injection.target = "follow_focus".into();
    let run = Running::spawn(
        "e2e-follow",
        config,
        "First sentence.",
        Some("Second sentence."),
    );
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || read_text(form.edit_a).trim()
            == "First sentence."),
        "first sentence not typed into A: {:?}",
        read_text(form.edit_a)
    );
    // The user clicks field B (real mouse click) after sentence 1.
    assert!(form.click(form.edit_b), "cannot click field B");
    run.stop();
    assert!(
        pump_until(5_000, || read_text(form.edit_b) == "Second sentence."),
        "second sentence not typed into B: {:?}",
        read_text(form.edit_b)
    );
    assert_eq!(
        read_text(form.edit_a).trim(),
        "First sentence.",
        "A changed"
    );
    assert!(run.recovery().is_empty(), "nothing goes to recovery");
}

/// A focused password field never receives dictated text (follow_focus):
/// the sentence is held while dictation runs and goes to recovery at Stop.
#[test]
fn password_field_never_receives_live_text_follow_focus() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e password follow") else {
        return;
    };
    assert!(form.move_focus(form.password), "cannot focus password");
    let mut config = Config::default();
    config.processing.enabled = false;
    config.injection.target = "follow_focus".into();
    let run = Running::spawn("e2e-pw-follow", config, "Secret words here.", None);
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || run.snapshot().pending_segments >= 1),
        "sentence was not held for a valid field"
    );
    assert_eq!(read_text(form.password), "", "typed into a password field");
    run.stop();
    assert_eq!(read_text(form.password), "", "typed into a password field");
    assert_eq!(read_text(form.edit_a), "");
    assert_eq!(read_text(form.edit_b), "");
    let recovery = run.recovery();
    assert!(
        recovery.iter().any(|t| t.contains("Secret words here.")),
        "held sentence must go to recovery: {recovery:?}"
    );
}

/// The same in `locked` mode: the password field focused at Start is
/// refused as the target, so the sentence is parked, never typed.
#[test]
fn password_field_never_receives_live_text_locked() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e password locked") else {
        return;
    };
    assert!(form.move_focus(form.password), "cannot focus password");
    let mut config = Config::default();
    config.processing.enabled = false;
    config.injection.target = "locked".into();
    let run = Running::spawn("e2e-pw-locked", config, "Secret words here.", None);
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || !run.recovery().is_empty()),
        "sentence was not parked for recovery"
    );
    run.stop();
    assert_eq!(read_text(form.password), "", "typed into a password field");
    assert_eq!(read_text(form.edit_a), "");
    let recovery = run.recovery();
    assert!(
        recovery.iter().any(|t| t.contains("Secret words here.")),
        "parked sentence must be in recovery: {recovery:?}"
    );
}

/// Window binding: the second sentence is already being spoken (provisional
/// words) when the user clicks a text field in another window. That
/// sentence stays bound to the first window: it is not typed into the new
/// window (nor back into the old one, which lost focus) — it is held in
/// recovery.
#[test]
fn window_switch_mid_sentence_holds_the_sentence_in_recovery() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e window switch") else {
        return;
    };
    // Side by side (no overlap), so a click lands on the other window.
    let other = match Form::new_at(20, 160) {
        Ok(other) => other,
        Err(e) => {
            skip(format!("e2e window switch: second window: {e}"));
            return;
        }
    };
    if !form.focus(form.edit_a) {
        skip("e2e window switch: cannot focus the first window".into());
        return;
    }
    let mut first = words("First sentence.", 0.0);
    let second_open = words("Second", 3.0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![
                AsrEvent::Committed(std::mem::take(&mut first)),
                AsrEvent::Partial {
                    open: second_open,
                    tail: vec![],
                },
            ],
        )
        .finish_with(vec![AsrEvent::Committed(words("Second sentence.", 3.0))])
        .build_factory(&["fa", "en"]);
    let mut config = Config::default();
    config.processing.enabled = false;
    config.injection.target = "follow_focus".into();
    let run = Running::spawn_script("e2e-switch", config, script);
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || read_text(form.edit_a).trim()
            == "First sentence."
            && !run.snapshot().provisional_text.is_empty()),
        "first sentence not typed / second not open: {:?}",
        read_text(form.edit_a)
    );
    // Mid-sentence: the user clicks a field in the other window.
    assert!(other.click(other.edit_a), "cannot click the other window");
    assert!(other.focused(other.edit_a), "other window not focused");
    run.stop();
    pump(300);
    assert_eq!(read_text(other.edit_a), "", "typed into the new window");
    assert_eq!(
        read_text(form.edit_a).trim(),
        "First sentence.",
        "the first window changed"
    );
    let recovery = run.recovery();
    assert!(
        recovery.iter().any(|t| t.contains("Second sentence.")),
        "the interrupted sentence must be held in recovery: {recovery:?}"
    );
}

/// Focus moved by a program (no click, no key): the next sentence is not
/// re-bound to the newly focused field; it is held in recovery.
#[test]
fn focus_moved_without_user_input_is_not_followed() {
    let _g = guard();
    let Some(form) = form_or_skip("e2e no-click") else {
        return;
    };
    let mut config = Config::default();
    config.processing.enabled = false;
    config.injection.target = "follow_focus".into();
    let run = Running::spawn(
        "e2e-noclick",
        config,
        "First sentence.",
        Some("Second sentence."),
    );
    run.post(UiAction::Start);
    assert!(
        pump_until(10_000, || read_text(form.edit_a).trim()
            == "First sentence."),
        "first sentence not typed into A: {:?}",
        read_text(form.edit_a)
    );
    // A program (not the user) moves focus to B, well after our keystrokes.
    pump(600);
    assert!(form.move_focus(form.edit_b), "cannot move focus to B");
    run.stop();
    pump(300);
    assert_eq!(
        read_text(form.edit_b),
        "",
        "followed a focus change nobody chose"
    );
    assert_eq!(read_text(form.edit_a).trim(), "First sentence.");
    let recovery = run.recovery();
    assert!(
        recovery.iter().any(|t| t.contains("Second sentence.")),
        "held sentence must be in recovery: {recovery:?}"
    );
}
