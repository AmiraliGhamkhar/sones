//! Windows-only acceptance tests for the native overlay and the desktop
//! wiring (M2). They drive real Win32 input (`SetCursorPos` + `SendInput`
//! mouse clicks and hotkey keystrokes) against a real EDIT control.
//!
//! What they prove:
//! * clicking the overlay's buttons, dragging it and pressing the global
//!   hotkey never move foreground or keyboard focus away from the user's
//!   window;
//! * hotkey → Start → (scripted ASR on mock audio) → hotkey → Stop types
//!   the final text into the EDIT control that had focus at Start, through
//!   the real `ApplicationService` and `Win32Platform`.
//!
//! Like `injection_windows.rs`, every test first proves the session has an
//! input desktop and SKIPS loudly otherwise; it never fakes a pass.

#![cfg(windows)]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT,
    SendInput, SetFocus, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetWindowRect, GetWindowThreadProcessId, HMENU, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SendMessageW, SetCursorPos, SetForegroundWindow, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_GETTEXT, WM_GETTEXTLENGTH, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};

use sones::ui::floating::{UiAction, UiMailbox, UiSnapshot};
use sones::ui::hotkey::Hotkey;
use sones::ui::layout;
use sones::ui::overlay::Overlay;

fn guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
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

struct Target {
    main: HWND,
    edit: HWND,
}

impl Target {
    fn new() -> Option<Self> {
        // SAFETY: a null module name asks for this test executable's own handle; nothing is borrowed.
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.ok()?.into();
        static CLASS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let class = wide("sones_overlay_test_target");
        let ok = *CLASS.get_or_init(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                lpszClassName: windows::core::PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            // SAFETY: the WNDCLASSW points at a NUL-terminated class name and a window procedure that live for the whole test process.
            unsafe { RegisterClassW(&wc) != 0 }
        });
        if !ok {
            return None;
        }
        let title = wide("sones overlay test target");
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
        let main = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::PCWSTR(class.as_ptr()),
                windows::core::PCWSTR(title.as_ptr()),
                WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0),
                600,
                400,
                480,
                240,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .ok()?;
        let edit_class = wide("EDIT");
        let empty = wide("");
        // SAFETY: class and title are NUL-terminated UTF-16 buffers that outlive the call; the class is registered (or a system class); no create parameter is passed.
        let edit = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::PCWSTR(edit_class.as_ptr()),
                windows::core::PCWSTR(empty.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | 0x0004),
                10,
                10,
                440,
                120,
                Some(main),
                Some(HMENU(core::ptr::without_provenance_mut(1))),
                Some(instance),
                None,
            )
        }
        .ok()?;
        Some(Self { main, edit })
    }

    fn focus(&self) -> bool {
        // SAFETY: plain Win32 queries/attach calls with value arguments (thread ids, window handles); nothing is borrowed, and any attach is undone before returning.
        unsafe {
            let ours = GetCurrentThreadId();
            let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            if fg_thread != 0 && fg_thread != ours {
                let _ = AttachThreadInput(ours, fg_thread, true);
            }
            let _ = SetForegroundWindow(self.main);
            let _ = SetFocus(Some(self.edit));
            if fg_thread != 0 && fg_thread != ours {
                let _ = AttachThreadInput(ours, fg_thread, false);
            }
        }
        pump(150);
        self.still_focused()
    }

    fn still_focused(&self) -> bool {
        // SAFETY: no arguments and no preconditions.
        unsafe { GetForegroundWindow() == self.main && GetFocus() == self.edit }
    }

    fn text(&self) -> String {
        // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
        let len = unsafe { SendMessageW(self.edit, WM_GETTEXTLENGTH, None, None) }.0 as usize;
        let mut buf = vec![0u16; len + 1];
        // SAFETY: a synchronous message to a test control on this thread; any pointer passed is a live local buffer of the size given.
        let n = unsafe {
            SendMessageW(
                self.edit,
                WM_GETTEXT,
                Some(WPARAM(buf.len())),
                Some(LPARAM(buf.as_mut_ptr() as isize)),
            )
        }
        .0 as usize;
        String::from_utf16_lossy(&buf[..n.min(buf.len())])
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: the window was created by this test on this thread and is destroyed once.
        unsafe {
            let _ = DestroyWindow(self.main);
        }
        pump(10);
    }
}

/// CI sets `SONES_REQUIRE_INPUT_DESKTOP=1`: there a skip would hide a
/// missing proof, so it fails instead.
fn skip(message: String) {
    if std::env::var_os("SONES_REQUIRE_INPUT_DESKTOP").is_some_and(|v| v == "1") {
        panic!("{message} (SONES_REQUIRE_INPUT_DESKTOP=1 forbids skipping)");
    }
    eprintln!("SKIP {message}");
}

fn target_or_skip(name: &str) -> Option<Target> {
    let Some(target) = Target::new() else {
        skip(format!("{name}: cannot create test windows"));
        return None;
    };
    if !target.focus() {
        skip(format!(
            "{name}: no input desktop (SetForegroundWindow failed)"
        ));
        return None;
    }
    Some(target)
}

fn mouse(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> bool {
    // SAFETY: the INPUT slice is fully initialised and `cbSize` is size_of::<INPUT>(), as the API requires.
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    n as usize == inputs.len()
}

fn window_origin(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    // SAFETY: `r` is a live local RECT the call fills; any window handle is accepted.
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    (r.left, r.top)
}

fn click_at(x: i32, y: i32) -> bool {
    // SAFETY: plain value arguments; no preconditions.
    unsafe { SetCursorPos(x, y) }.is_ok()
        && send(&[mouse(MOUSEEVENTF_LEFTDOWN), mouse(MOUSEEVENTF_LEFTUP)])
}

/// Click the center of the round button.
fn click_button(overlay: &Overlay) -> bool {
    let (ox, oy) = window_origin(overlay.hwnd());
    let size = overlay.size();
    click_at(ox + size / 2, oy + size / 2)
}

/// Unusual combination so the test never collides with a real binding.
const TEST_HOTKEY: &str = "Ctrl+Alt+Shift+F11";
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_F11: u16 = 0x7A;

fn press_test_hotkey() -> bool {
    send(&[
        key(VK_CONTROL, false),
        key(VK_MENU, false),
        key(VK_SHIFT, false),
        key(VK_F11, false),
        key(VK_F11, true),
        key(VK_SHIFT, true),
        key(VK_MENU, true),
        key(VK_CONTROL, true),
    ])
}

fn wait_action(rx: &Receiver<UiAction>, ms: u64) -> Option<UiAction> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        pump(10);
        if let Ok(action) = rx.try_recv() {
            return Some(action);
        }
    }
    None
}

fn overlay_at(mailbox: UiMailbox, x: i32, y: i32) -> Overlay {
    let initial = UiSnapshot {
        overlay_position: (x, y),
        ..UiSnapshot::default()
    };
    Overlay::create(mailbox, initial, false).expect("overlay window")
}

#[test]
fn overlay_clicks_drag_and_hotkey_never_take_focus() {
    let _g = guard();
    let Some(target) = target_or_skip("overlay focus") else {
        return;
    };
    let (mailbox, rx) = UiMailbox::new(8);
    let mut overlay = overlay_at(mailbox.clone(), 40, 40);
    overlay.show();
    pump(150);
    assert!(target.still_focused(), "showing the overlay stole focus");

    // The window is the round button: its size matches the layout and
    // the accessible name says what it is.
    let size = overlay.size();
    assert!(size >= layout::button_size(96), "size {size}");
    let mut r = RECT::default();
    // SAFETY: `r` is a live local RECT the call fills; any window handle is accepted.
    unsafe {
        let _ = GetWindowRect(overlay.hwnd(), &mut r);
    }
    assert_eq!((r.right - r.left, r.bottom - r.top), (size, size));
    // The layered bitmap is round: opaque in the middle, transparent in
    // the square's corners (so clicks there fall through).
    assert_eq!(overlay.frame_alpha(size / 2, size / 2), Some(255));
    for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
        assert_eq!(overlay.frame_alpha(x, y), Some(0), "corner {x},{y}");
    }
    assert!(
        overlay.accessible_name().starts_with("Sones"),
        "{}",
        overlay.accessible_name()
    );

    // Left click toggles.
    assert!(click_button(&overlay), "SendInput click failed");
    assert_eq!(wait_action(&rx, 1000), Some(UiAction::Start));
    assert!(target.still_focused(), "clicking the button stole focus");

    // Drag by 30 px: the new position is posted for saving, and a drag
    // never toggles dictation.
    let (ox, oy) = window_origin(overlay.hwnd());
    // SAFETY: plain value arguments; no preconditions.
    unsafe {
        let _ = SetCursorPos(ox + size / 2, oy + size / 2);
    }
    assert!(send(&[mouse(MOUSEEVENTF_LEFTDOWN)]));
    pump(50);
    // SAFETY: plain value arguments; no preconditions.
    unsafe {
        let _ = SetCursorPos(ox + size / 2 + 30, oy + size / 2 + 30);
    }
    // A real move event so WM_MOUSEMOVE is delivered under capture.
    assert!(send(&[mouse(
        windows::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_MOVE
    )]));
    pump(50);
    assert!(send(&[mouse(MOUSEEVENTF_LEFTUP)]));
    match wait_action(&rx, 1000) {
        Some(UiAction::SetOverlayPosition { x, y }) => {
            assert_eq!((x, y), (ox + 30, oy + 30));
        }
        other => panic!("expected SetOverlayPosition, got {other:?}"),
    }
    assert_eq!(wait_action(&rx, 300), None, "a drag must not toggle");
    assert!(target.still_focused(), "dragging the button stole focus");

    // Global hotkey.
    match overlay.register_hotkey(&Hotkey::parse(TEST_HOTKEY).unwrap()) {
        Ok(()) => {
            assert!(press_test_hotkey(), "SendInput hotkey failed");
            assert_eq!(wait_action(&rx, 1000), Some(UiAction::Start));
            assert!(target.still_focused(), "the hotkey stole focus");
        }
        Err(e) => eprintln!("SKIP (subcase) hotkey: {e}"),
    }
    assert_eq!(target.text(), "", "no input may reach the target");

    // A click in the transparent corner is not a button click.
    let (ox, oy) = window_origin(overlay.hwnd());
    assert!(click_at(ox + 1, oy + 1), "SendInput corner click failed");
    assert_eq!(
        wait_action(&rx, 300),
        None,
        "a corner click must not toggle"
    );
    drop(overlay);
}

#[cfg(feature = "cpal")]
mod end_to_end {
    use super::*;

    use sones::app::composition::{ApplicationCore, ApplicationService};
    use sones::asr::AsrEvent;
    use sones::audio::convert::SampleFormat;
    use sones::audio::device::{ActiveFormat, DeviceInfo};
    use sones::audio::mock::{MockDevice, MockFailures, MockHost, MockTape};
    use sones::config::Config;
    use sones::dictation::fixtures::{ScriptedEngine, word};
    use sones::injection::platform::Win32Platform;
    use sones::injection::recovery_store::RecoveryStore;

    fn host() -> MockHost {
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

    /// Hotkey → Start, speech (scripted), hotkey → Stop: the final text
    /// lands in the EDIT that had focus at Start, through the real
    /// service thread and real SendInput, while the overlay is up.
    #[test]
    fn hotkey_dictation_types_final_text_into_the_focused_edit() {
        let _g = guard();
        let Some(target) = target_or_skip("end-to-end") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("sones-e2e-{}", std::process::id()));
        let mut config = Config::default();
        config.asr.engine = "null".into();
        config.processing.enabled = false;
        // This test pins the on-stop mode; live mode is covered below.
        config.injection.mode = "on_stop".into();
        let engine = ScriptedEngine::builder()
            .on_frames(
                1600,
                vec![AsrEvent::Committed(vec![word("hello", 0.0, 0.3)])],
            )
            .build_factory(&["en"]);
        let core = ApplicationCore::new(
            config,
            engine,
            sones::asr::model_assets::ModelCapabilities { eou_head: true },
            host(),
            Win32Platform::new(),
            RecoveryStore::in_dir(&dir),
        )
        .unwrap();
        let (mailbox, actions) = UiMailbox::new(8);
        let service = ApplicationService::spawn(core, mailbox.clone(), actions).unwrap();
        let mut overlay = overlay_at(mailbox, 40, 40);
        overlay.show();
        if let Err(e) = overlay.register_hotkey(&Hotkey::parse(TEST_HOTKEY).unwrap()) {
            skip(format!("end-to-end: hotkey unavailable: {e}"));
            return;
        }
        pump(100);
        assert!(target.still_focused());

        assert!(press_test_hotkey());
        let deadline = Instant::now() + Duration::from_secs(10);
        while overlay.snapshot().finalized_text != "hello" && Instant::now() < deadline {
            pump(20);
        }
        assert_eq!(overlay.snapshot().finalized_text, "hello");
        assert!(target.still_focused(), "dictating moved focus");

        assert!(press_test_hotkey());
        let deadline = Instant::now() + Duration::from_secs(10);
        while target.text() != "hello" && Instant::now() < deadline {
            pump(20);
        }
        assert_eq!(target.text(), "hello", "final text was not typed");
        assert!(target.still_focused());

        drop(overlay);
        service.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Live mode: a committed sentence is typed into the EDIT that had
    /// focus at Start while dictation is still running, and Stop does not
    /// type it again.
    #[test]
    fn live_mode_types_sentence_before_stop_without_duplicates() {
        let _g = guard();
        let Some(target) = target_or_skip("end-to-end live") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("sones-e2e-live-{}", std::process::id()));
        let mut config = Config::default();
        config.asr.engine = "null".into();
        config.processing.enabled = false;
        config.injection.mode = "live".into();
        let engine = ScriptedEngine::builder()
            .on_frames(
                1600,
                vec![AsrEvent::Committed(vec![word("hello.", 0.0, 0.3)])],
            )
            .build_factory(&["en"]);
        let core = ApplicationCore::new(
            config,
            engine,
            sones::asr::model_assets::ModelCapabilities { eou_head: true },
            host(),
            Win32Platform::new(),
            RecoveryStore::in_dir(&dir),
        )
        .unwrap();
        let (mailbox, actions) = UiMailbox::new(8);
        let service = ApplicationService::spawn(core, mailbox.clone(), actions).unwrap();
        let mut overlay = overlay_at(mailbox, 40, 40);
        overlay.show();
        if let Err(e) = overlay.register_hotkey(&Hotkey::parse(TEST_HOTKEY).unwrap()) {
            skip(format!("end-to-end live: hotkey unavailable: {e}"));
            return;
        }
        pump(100);
        assert!(target.still_focused());

        assert!(press_test_hotkey());
        let deadline = Instant::now() + Duration::from_secs(10);
        while target.text() != "hello." && Instant::now() < deadline {
            pump(20);
        }
        assert_eq!(target.text(), "hello.", "sentence was not typed live");
        assert!(target.still_focused(), "dictating moved focus");

        assert!(press_test_hotkey());
        let deadline = Instant::now() + Duration::from_secs(10);
        while overlay.snapshot().state != sones::dictation::DictationState::Stopped
            && Instant::now() < deadline
        {
            pump(20);
        }
        pump(200);
        assert_eq!(target.text(), "hello.", "Stop typed the sentence again");
        assert!(target.still_focused());

        drop(overlay);
        service.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }
}
