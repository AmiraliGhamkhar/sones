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
    /// Number of upcoming `send_unicode` calls that fail outright.
    fail_sends: Arc<Mutex<usize>>,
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
        {
            let mut fail = self.fail_sends.lock().unwrap();
            if *fail > 0 {
                *fail -= 1;
                return Err(RefuseReason::SendInputFailed {
                    delivered_units: 0,
                    planned_units: events.len() / 2,
                });
            }
        }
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

/// The original fixtures pin the on-stop delivery mode (one injection at
/// Stop, text exactly as committed); live mode has its own tests below.
fn core(focus: CurrentFocus) -> CoreFixture {
    core_with(focus, MockFailures::default())
}

fn core_with(focus: CurrentFocus, failures: MockFailures) -> CoreFixture {
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![word("hello", 0.0, 0.3)])],
        )
        .build_factory(&["en"]);
    let (core, sent, focus, dir, _fail) = build_core(focus, failures, "on_stop", script);
    (core, sent, focus, dir)
}

/// [`CoreFixture`] plus the fake platform's "fail the next N sends" knob.
type LiveFixture = (
    ApplicationCore<MockHost, FakeInjection>,
    SentLog,
    Arc<Mutex<CurrentFocus>>,
    std::path::PathBuf,
    Arc<Mutex<usize>>,
);

/// Core with an explicit delivery mode and engine script; also returns the
/// fake platform's "fail the next N sends" knob.
fn build_core(
    focus: CurrentFocus,
    failures: MockFailures,
    mode: &str,
    script: sones::dictation::EngineFactory,
) -> LiveFixture {
    build_core_cfg(focus, failures, mode, script, |_| {})
}

fn build_core_cfg(
    focus: CurrentFocus,
    failures: MockFailures,
    mode: &str,
    script: sones::dictation::EngineFactory,
    tweak: impl FnOnce(&mut Config),
) -> LiveFixture {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let fail_sends = Arc::new(Mutex::new(0));
    let shared_focus = Arc::new(Mutex::new(focus));
    let mut config = Config::default();
    config.asr.engine = "null".into(); // factory below is the deterministic scripted engine
    config.processing.enabled = false;
    config.injection.mode = mode.into();
    tweak(&mut config);
    let dir = std::env::temp_dir().join(format!(
        "sones-app-integration-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let core = ApplicationCore::new(
        config,
        script,
        sones::asr::model_assets::ModelCapabilities { eou_head: true },
        host_with_failures(failures),
        FakeInjection {
            current: Arc::clone(&shared_focus),
            sent: Arc::clone(&sent),
            fail_sends: Arc::clone(&fail_sends),
        },
        RecoveryStore::in_dir(&dir),
    )
    .unwrap();
    (core, sent, shared_focus, dir, fail_sends)
}

/// Everything the fake platform "typed", decoded from its SendInput log.
fn typed(sent: &SentLog) -> String {
    let units: Vec<u16> = sent
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .filter(|event| !event.key_up)
        .map(|event| event.unit)
        .collect();
    String::from_utf16(&units).unwrap()
}

/// Pump audio and live delivery (as the service loop does) until `done`.
fn pump_until(
    app: &mut ApplicationCore<MockHost, FakeInjection>,
    mut done: impl FnMut(&mut ApplicationCore<MockHost, FakeInjection>) -> bool,
) {
    for _ in 0..400 {
        app.pump_audio().unwrap();
        app.pump_live().unwrap();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("condition not reached while pumping");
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

fn sentences_script() -> sones::dictation::EngineFactory {
    ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![
                word("First", 0.0, 0.3),
                word("sentence.", 0.3, 0.6),
            ])],
        )
        .on_frames(
            3200,
            vec![AsrEvent::Committed(vec![
                word("second", 0.7, 0.9),
                word("one.", 0.9, 1.1),
            ])],
        )
        .on_frames(
            4800,
            vec![AsrEvent::Committed(vec![word("tail", 1.2, 1.4)])],
        )
        .finish_with(vec![AsrEvent::Committed(vec![word("end", 1.5, 1.7)])])
        .build_factory(&["en"])
}

#[test]
fn live_mode_types_committed_sentences_in_order_before_stop() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, _focus, dir, _fail) =
        build_core(focus, MockFailures::default(), "live", sentences_script());
    app.start().unwrap();
    pump_until(&mut app, |app| {
        app.ui_snapshot().finalized_text == "First sentence. second one. tail"
    });
    app.pump_live().unwrap();
    // Both finished sentences are typed before Stop; the open chunk "tail"
    // has no sentence end yet and waits.
    assert_eq!(typed(&sent), "First sentence. second one.");

    let outcome = app.stop().unwrap();
    // Stop flushes only the remainder, joined with one space and closed
    // with a full stop.
    assert_eq!(typed(&sent), "First sentence. second one. tail end.");
    assert_eq!(
        outcome.finalized_text,
        "First sentence. second one. tail end."
    );
    assert!(outcome.segments >= 2, "segments: {}", outcome.segments);
    assert!(outcome.delivery.as_ref().unwrap().fully_delivered());

    // Repeated Stop never re-injects.
    let again = app.stop().unwrap();
    assert_eq!(again.finalized_text, outcome.finalized_text);
    app.stop().unwrap();
    assert_eq!(typed(&sent), "First sentence. second one. tail end.");
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_mode_pump_after_stop_and_next_episode_do_not_duplicate() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, _focus, dir, _fail) =
        build_core(focus, MockFailures::default(), "live", sentences_script());
    app.start().unwrap();
    pump_until(&mut app, |_| typed(&sent) == "First sentence. second one.");
    app.stop().unwrap();
    let after_stop = typed(&sent);
    for _ in 0..5 {
        app.pump_audio().unwrap();
        app.pump_live().unwrap();
    }
    assert_eq!(typed(&sent), after_stop);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn on_stop_mode_types_nothing_until_stop_then_everything_once() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, _focus, dir, _fail) = build_core(
        focus,
        MockFailures::default(),
        "on_stop",
        sentences_script(),
    );
    app.start().unwrap();
    pump_until(&mut app, |app| {
        app.ui_snapshot().finalized_text == "First sentence. second one. tail"
    });
    assert!(sent.lock().unwrap().is_empty(), "on_stop typed before Stop");
    let outcome = app.stop().unwrap();
    // Previous behavior: the joined transcript, no added punctuation.
    assert_eq!(
        outcome.finalized_text,
        "First sentence. second one. tail end"
    );
    assert_eq!(typed(&sent), "First sentence. second one. tail end");
    assert_eq!(outcome.segments, 1);
    app.stop().unwrap();
    assert_eq!(typed(&sent), "First sentence. second one. tail end");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_mode_failure_is_sticky_for_the_rest_of_the_episode() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, _focus, dir, fail) =
        build_core(focus, MockFailures::default(), "live", sentences_script());
    // The first live delivery fails (and the clipboard fallback is
    // unavailable), so it is parked for recovery.
    *fail.lock().unwrap() = 1;
    app.start().unwrap();
    pump_until(&mut app, |app| !app.review_recovery().unwrap().is_empty());
    assert_eq!(typed(&sent), "");
    assert!(
        app.ui_snapshot().error_fa.is_some(),
        "failure must be shown"
    );
    // The platform works again, but later segments still go to recovery.
    let outcome = app.stop().unwrap();
    assert_eq!(typed(&sent), "", "nothing may be typed after a failure");
    let recovered = app.review_recovery().unwrap().join(" ");
    assert!(recovered.contains("First sentence."), "{recovered}");
    assert!(recovered.contains("tail end."), "{recovered}");
    let report = outcome.delivery.unwrap();
    assert!(!report.fully_delivered());
    assert!(report.recovered_text.contains("tail end."));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_mode_focus_change_parks_later_segments_and_never_types_elsewhere() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, shared_focus, dir, _fail) = build_core(
        focus.clone(),
        MockFailures::default(),
        "live",
        sentences_script(),
    );
    app.start().unwrap();
    pump_until(&mut app, |_| typed(&sent) == "First sentence. second one.");
    // Focus moves to another control: the Stop flush must not follow it,
    // and must stay parked even if focus comes back (sticky).
    *shared_focus.lock().unwrap() = make_current(20, 21, "Edit", true, true, 0);
    app.stop().unwrap();
    assert_eq!(typed(&sent), "First sentence. second one.");
    let recovered = app.review_recovery().unwrap();
    assert_eq!(recovered.len(), 1, "{recovered:?}");
    assert_eq!(recovered[0].trim(), "tail end.");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_mode_never_types_partial_text() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("maybe", 0.0, 0.3)],
                tail: vec![word("words", 0.3, 0.5)],
            }],
        )
        .build_factory(&["en"]);
    let (mut app, sent, _focus, dir, _fail) =
        build_core(focus, MockFailures::default(), "live", script);
    app.start().unwrap();
    pump_until(&mut app, |app| {
        app.ui_snapshot().provisional_text == "maybe words"
    });
    assert!(sent.lock().unwrap().is_empty());
    let outcome = app.stop().unwrap();
    assert!(sent.lock().unwrap().is_empty(), "partial text was typed");
    assert_eq!(outcome.finalized_text, "");
    assert!(outcome.delivery.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_mode_rewrite_of_typed_words_is_not_backspaced() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![word("helo.", 0.0, 0.3)])],
        )
        .finish_with(vec![AsrEvent::Replaced(vec![
            word("Hello.", 0.0, 0.3),
            word("More", 0.5, 0.7),
            word("text.", 0.7, 0.9),
        ])])
        .build_factory(&["en"]);
    let (mut app, sent, _focus, dir, _fail) =
        build_core(focus, MockFailures::default(), "live", script);
    app.start().unwrap();
    pump_until(&mut app, |_| typed(&sent) == "helo.");
    app.stop().unwrap();
    // Append-only: the typed word stays as typed; only new words follow.
    assert_eq!(typed(&sent), "helo. More text.");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn live_mode_runs_each_segment_through_the_pipeline() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![
                word("فشار", 0.0, 0.3),
                word("خون", 0.3, 0.5),
                word("\u{06F1}\u{06F2}\u{06F0}", 0.5, 0.8),
                word("روی", 0.8, 0.9),
                word("\u{06F8}\u{06F0}", 0.9, 1.1),
                word("است.", 1.1, 1.3),
            ])],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("دمای", 1.5, 1.7),
            word("بدن", 1.7, 1.9),
            word("\u{06F3}\u{06F7}", 1.9, 2.1),
        ])])
        .build_factory(&["fa"]);
    let (mut app, sent, _focus, dir, _fail) =
        build_core_cfg(focus, MockFailures::default(), "live", script, |config| {
            config.processing.enabled = true
        });
    app.start().unwrap();
    pump_until(&mut app, |_| !typed(&sent).is_empty());
    let first = typed(&sent);
    // ASCII digits (D4) from the pipeline; the measurement is untouched.
    assert!(first.contains("120 روی 80"), "{first}");
    assert!(first.ends_with('.'), "{first}");
    app.stop().unwrap();
    let all = typed(&sent);
    assert!(all.starts_with(&first));
    let rest = &all[first.len()..];
    assert!(rest.starts_with(' ') && !rest.starts_with("  "), "{rest:?}");
    assert!(rest.contains("37"), "{rest}");
    assert!(rest.ends_with('.'), "{rest}");
    let _ = std::fs::remove_dir_all(dir);
}
