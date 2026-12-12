//! End-to-end application composition tests use synthetic audio/text and a
//! fake input platform; no real transcript or Windows keystroke is generated.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use sones::app::composition::ApplicationCore;
use sones::asr::AsrEvent;
use sones::audio::convert::SampleFormat;
use sones::audio::device::{ActiveFormat, DeviceInfo};
use sones::audio::mock::{MockDevice, MockFailures, MockHost, MockTape};
use sones::config::Config;
use sones::dictation::fixtures::{ScriptedEngine, word};
use sones::injection::clipboard::ClipboardSnapshot;
use sones::injection::focus::{make_current, make_target};
use sones::injection::recovery_store::RecoveryStore;
use sones::injection::unicode::UnicodeEvent;
use sones::injection::{CurrentFocus, FocusTarget, InjectionPlatform, RefuseReason, WindowId};

#[derive(Clone)]
struct FakeInjection {
    current: Arc<Mutex<CurrentFocus>>,
    sent: Arc<Mutex<Vec<Vec<UnicodeEvent>>>>,
}

impl InjectionPlatform for FakeInjection {
    fn capture_focus(&mut self) -> Result<(FocusTarget, CurrentFocus), RefuseReason> {
        let current = self.current.lock().unwrap().clone();
        let target = make_target(
            current.foreground,
            current.focus,
            5,
            &current.focus_class,
            1,
        );
        Ok((target, current))
    }

    fn query_focus(&mut self) -> Result<CurrentFocus, RefuseReason> {
        Ok(self.current.lock().unwrap().clone())
    }

    fn window_alive(&mut self, _window: WindowId) -> bool {
        self.current.lock().unwrap().focus_alive
    }

    fn send_unicode(&mut self, events: &[UnicodeEvent]) -> Result<usize, RefuseReason> {
        self.sent.lock().unwrap().push(events.to_vec());
        Ok(events.iter().filter(|event| !event.key_up).count())
    }

    fn clipboard_snapshot(&mut self) -> Result<ClipboardSnapshot, RefuseReason> {
        Err(RefuseReason::ClipboardUnavailable {
            detail: "unused in fake integration test".into(),
        })
    }

    fn clipboard_sequence(&mut self) -> u32 {
        0
    }

    fn clipboard_write_text(
        &mut self,
        _snapshot: &ClipboardSnapshot,
        _text: &str,
    ) -> Result<u32, RefuseReason> {
        Err(RefuseReason::ClipboardUnavailable {
            detail: "unused in fake integration test".into(),
        })
    }

    fn clipboard_restore(
        &mut self,
        _snapshot: &ClipboardSnapshot,
        _sequence_after_our_write: u32,
    ) -> Result<(), RefuseReason> {
        Ok(())
    }

    fn send_paste(&mut self) -> Result<(), RefuseReason> {
        Ok(())
    }

    fn now_ms(&mut self) -> u64 {
        2
    }
}

fn host_with_failures(failures: MockFailures) -> MockHost {
    let mut tape = MockTape::new();
    // 24,000 mono 48 kHz samples become roughly 8,000 16 kHz frames.
    tape.push_typed(&vec![0.25f32; 24_000]);
    MockHost::new(
        vec![MockDevice {
            info: DeviceInfo {
                name: "mock microphone".into(),
                is_default: true,
                max_input_channels: 1,
                default_sample_rate: 48_000,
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
        failures,
    )
}

/// Every `SendInput` batch the fake platform received, in order.
type SentLog = Arc<Mutex<Vec<Vec<UnicodeEvent>>>>;

/// The core under test plus handles the test uses to observe and steer it:
/// the sent-input log, the mutable focus, and the recovery directory.
type CoreFixture = (
    ApplicationCore<MockHost, FakeInjection>,
    SentLog,
    Arc<Mutex<CurrentFocus>>,
    std::path::PathBuf,
);

fn core(focus: CurrentFocus) -> CoreFixture {
    core_with(focus, MockFailures::default())
}

fn core_with(focus: CurrentFocus, failures: MockFailures) -> CoreFixture {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let shared_focus = Arc::new(Mutex::new(focus));
    let mut config = Config::default();
    config.asr.engine = "null".into(); // factory below is the deterministic scripted engine
    config.processing.enabled = false;
    let dir = std::env::temp_dir().join(format!(
        "sones-app-integration-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![word("hello", 0.0, 0.3)])],
        )
        .build_factory(&["en"]);
    let core = ApplicationCore::new(
        config,
        script,
        sones::asr::model_assets::ModelCapabilities { eou_head: true },
        host_with_failures(failures),
        FakeInjection {
            current: Arc::clone(&shared_focus),
            sent: Arc::clone(&sent),
        },
        RecoveryStore::in_dir(&dir),
    )
    .unwrap();
    (core, sent, shared_focus, dir)
}

#[test]
fn full_lifecycle_audio_asr_pipeline_focus_injection_and_idempotent_stop() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, _shared_focus, dir) = core(focus);
    assert!(app.microphone_available());
    app.start().unwrap();
    app.start().unwrap(); // idempotent; no overlapping capture/session

    for _ in 0..100 {
        app.pump_audio().unwrap();
        if app.ui_snapshot().finalized_text == "hello" {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let outcome = app.stop().unwrap();
    assert_eq!(outcome.finalized_text, "hello");
    assert!(outcome.delivery.as_ref().unwrap().fully_delivered());
    assert_eq!(app.stop().unwrap().finalized_text, "hello");
    assert!(!sent.lock().unwrap().is_empty());
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn focus_change_parks_text_locally_and_never_sends_to_new_target() {
    let focused = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, shared_focus, dir) = core(focused);
    app.start().unwrap();
    for _ in 0..100 {
        app.pump_audio().unwrap();
        if app.ui_snapshot().finalized_text == "hello" {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // Model a foreground/focused control change while dictation is active.
    // The originally captured target must be refused at Stop.
    *shared_focus.lock().unwrap() = make_current(20, 21, "Edit", true, true, 0);
    let outcome = app.stop().unwrap();
    assert_eq!(outcome.finalized_text, "hello");
    assert!(sent.lock().unwrap().is_empty());
    assert_eq!(app.review_recovery().unwrap(), vec!["hello".to_string()]);
    app.clear_recovery().unwrap();
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn capture_stop_failure_still_finalizes_and_delivers_text() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, _shared_focus, dir) = core_with(
        focus,
        MockFailures {
            stop: Some("synthetic pause failure".into()),
            ..MockFailures::default()
        },
    );
    app.start().unwrap();
    for _ in 0..100 {
        app.pump_audio().unwrap();
        if app.ui_snapshot().finalized_text == "hello" {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let outcome = app
        .stop()
        .expect("a capture stop failure must not abort Stop");
    assert_eq!(outcome.finalized_text, "hello");
    assert!(outcome.delivery.as_ref().unwrap().fully_delivered());
    assert!(!sent.lock().unwrap().is_empty());
    let snapshot = app.ui_snapshot();
    assert!(snapshot.error_fa.is_some(), "the failure must be shown");
    assert!(!snapshot.microphone_available);
    let _ = std::fs::remove_dir_all(dir);
}
