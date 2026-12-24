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
use sones::injection::focus::{make_current, target_from_current};
use sones::injection::recovery_store::RecoveryStore;
use sones::injection::unicode::UnicodeEvent;
use sones::injection::{
    CurrentFocus, FocusTarget, InjectionPlatform, RefuseReason, UiaFacts, WindowId,
};

#[derive(Clone)]
struct FakeInjection {
    current: Arc<Mutex<CurrentFocus>>,
    sent: Arc<Mutex<Vec<Vec<UnicodeEvent>>>>,
    /// Number of upcoming `send_unicode` calls that fail outright.
    fail_sends: Arc<Mutex<usize>>,
    /// Every delivered batch with the control that had focus, as text.
    sent_to: Arc<Mutex<Vec<(WindowId, String)>>>,
    /// Focus the "user" moves to right after the next successful send.
    after_send: Arc<Mutex<Option<CurrentFocus>>>,
    /// Whether the "user" clicked or pressed a key (real input) since the
    /// last delivery: what makes a focus change an explicit choice.
    user_input: Arc<Mutex<bool>>,
    /// The simulated text field: everything typed into it, in order;
    /// Backspace removes the last character.
    field: Arc<Mutex<String>>,
    /// Every Backspace batch: the control that had focus and the count.
    erased: Arc<Mutex<Vec<(WindowId, usize)>>>,
}

/// Monotonic origin for the fake platform clock.
fn fake_clock_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    2 + START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

impl InjectionPlatform for FakeInjection {
    fn capture_focus(&mut self) -> Result<(FocusTarget, CurrentFocus), RefuseReason> {
        let current = self.current.lock().unwrap().clone();
        let target = target_from_current(&current, 5, 1);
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
        let units: Vec<u16> = events
            .iter()
            .filter(|event| !event.key_up)
            .map(|event| event.unit)
            .collect();
        self.field
            .lock()
            .unwrap()
            .push_str(&String::from_utf16(&units).unwrap());
        let focus = self.current.lock().unwrap().focus;
        self.sent_to
            .lock()
            .unwrap()
            .push((focus, String::from_utf16(&units).unwrap()));
        if let Some(next) = self.after_send.lock().unwrap().take() {
            *self.current.lock().unwrap() = next;
        }
        Ok(units.len())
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
        fake_clock_ms()
    }

    fn user_input_since(&mut self, _since_ms: u64) -> bool {
        *self.user_input.lock().unwrap()
    }

    fn send_backspaces(&mut self, count: usize) -> Result<usize, RefuseReason> {
        let mut field = self.field.lock().unwrap();
        for _ in 0..count {
            field.pop();
        }
        let focus = self.current.lock().unwrap().focus;
        self.erased.lock().unwrap().push((focus, count));
        Ok(count)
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
    let (core, handles) = build_core_full(focus, failures, mode, script, tweak);
    (
        core,
        handles.sent,
        handles.focus,
        handles.dir,
        handles.fail_sends,
    )
}

/// Observation and steering handles of a core built by [`build_core_full`].
struct Handles {
    sent: SentLog,
    focus: Arc<Mutex<CurrentFocus>>,
    dir: std::path::PathBuf,
    fail_sends: Arc<Mutex<usize>>,
    sent_to: Arc<Mutex<Vec<(WindowId, String)>>>,
    after_send: Arc<Mutex<Option<CurrentFocus>>>,
    user_input: Arc<Mutex<bool>>,
    field: Arc<Mutex<String>>,
    erased: Arc<Mutex<Vec<(WindowId, usize)>>>,
}

fn build_core_full(
    focus: CurrentFocus,
    failures: MockFailures,
    mode: &str,
    script: sones::dictation::EngineFactory,
    tweak: impl FnOnce(&mut Config),
) -> (ApplicationCore<MockHost, FakeInjection>, Handles) {
    let sent_to = Arc::new(Mutex::new(Vec::new()));
    let after_send = Arc::new(Mutex::new(None));
    let user_input = Arc::new(Mutex::new(false));
    let field = Arc::new(Mutex::new(String::new()));
    let erased = Arc::new(Mutex::new(Vec::new()));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let fail_sends = Arc::new(Mutex::new(0));
    let shared_focus = Arc::new(Mutex::new(focus));
    let mut config = Config::default();
    config.asr.engine = "null".into(); // factory below is the deterministic scripted engine
    config.processing.enabled = false;
    config.injection.mode = mode.into();
    tweak(&mut config);
    // A per-process counter keeps parallel tests apart: the wall clock
    // alone can repeat on Windows, letting two tests share (and clear) one
    // recovery directory.
    static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sones-app-integration-{}-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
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
            sent_to: Arc::clone(&sent_to),
            after_send: Arc::clone(&after_send),
            user_input: Arc::clone(&user_input),
            field: Arc::clone(&field),
            erased: Arc::clone(&erased),
        },
        RecoveryStore::in_dir(&dir),
    )
    .unwrap();
    (
        core,
        Handles {
            sent,
            focus: shared_focus,
            dir,
            fail_sends,
            sent_to,
            after_send,
            user_input,
            field,
            erased,
        },
    )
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
fn locked_target_focus_change_parks_later_segments_and_never_types_elsewhere() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, sent, shared_focus, dir, _fail) = build_core_cfg(
        focus.clone(),
        MockFailures::default(),
        "live",
        sentences_script(),
        |config| config.injection.target = "locked".into(),
    );
    app.start().unwrap();
    pump_until(&mut app, |_| typed(&sent) == "First sentence. second one.");
    // Locked target: focus moves to another control: the Stop flush must not follow it,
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

// ---------------------------------------------------------------------------
// injection.target = "follow_focus" (default in live mode)
// ---------------------------------------------------------------------------

/// `ES_PASSWORD` style bit.
const ES_PASSWORD: i32 = 0x0020;

/// One sentence committed while dictating, one more at Stop.
fn two_sentence_script() -> sones::dictation::EngineFactory {
    ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![
                word("First", 0.0, 0.3),
                word("sentence.", 0.3, 0.6),
            ])],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("Second", 0.7, 0.9),
            word("one.", 0.9, 1.1),
        ])])
        .build_factory(&["en"])
}

fn follow_core(
    focus: CurrentFocus,
    target: &str,
) -> (ApplicationCore<MockHost, FakeInjection>, Handles) {
    let target = target.to_string();
    build_core_full(
        focus,
        MockFailures::default(),
        "live",
        two_sentence_script(),
        move |config| config.injection.target = target,
    )
}

fn sent_to(handles: &Handles) -> Vec<(WindowId, String)> {
    handles.sent_to.lock().unwrap().clone()
}

#[test]
fn follow_focus_is_the_default_target() {
    assert_eq!(Config::default().injection.target, "follow_focus");
}

#[test]
fn follow_focus_sends_the_next_sentence_to_the_newly_focused_field() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = follow_core(first, "follow_focus");
    // The user clicks a second text field right after the first sentence.
    *h.after_send.lock().unwrap() = Some(make_current(10, 12, "Edit", true, true, 0));
    *h.user_input.lock().unwrap() = true;
    app.start().unwrap();
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    app.stop().unwrap();
    // No leading separator in the new (empty) field.
    assert_eq!(
        sent_to(&h),
        vec![
            (11, "First sentence.".to_string()),
            (12, "Second one.".to_string()),
        ]
    );
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn follow_focus_never_types_into_a_password_field() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    for password in [
        // ES_PASSWORD style bit.
        make_current(10, 13, "Edit", true, true, ES_PASSWORD),
        // Platform password signal (EM_GETPASSWORDCHAR) without the bit.
        make_current(10, 13, "Edit", true, true, 0).with_password(true),
    ] {
        let (mut app, h) = follow_core(first.clone(), "follow_focus");
        *h.after_send.lock().unwrap() = Some(password);
        app.start().unwrap();
        pump_until(&mut app, |_| !sent_to(&h).is_empty());
        app.stop().unwrap();
        assert_eq!(sent_to(&h), vec![(11, "First sentence.".to_string())]);
        // Still pending at Stop: parked for explicit recovery.
        assert_eq!(
            app.review_recovery().unwrap(),
            vec!["Second one.".to_string()]
        );
        let _ = std::fs::remove_dir_all(&h.dir);
    }
}

#[test]
fn follow_focus_never_types_into_the_sones_overlay() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    for own in [
        make_current(30, 31, "Edit", true, true, 0).with_own_window(true),
        make_current(30, 30, "sones_overlay", true, true, 0),
    ] {
        let (mut app, h) = follow_core(first.clone(), "follow_focus");
        *h.after_send.lock().unwrap() = Some(own);
        app.start().unwrap();
        pump_until(&mut app, |_| !sent_to(&h).is_empty());
        app.stop().unwrap();
        assert_eq!(sent_to(&h), vec![(11, "First sentence.".to_string())]);
        assert_eq!(
            app.review_recovery().unwrap(),
            vec!["Second one.".to_string()]
        );
        let _ = std::fs::remove_dir_all(&h.dir);
    }
}

#[test]
fn follow_focus_holds_sentences_in_the_overlay_and_flushes_them_to_recovery_at_stop() {
    // Focus is on a non-text control for the whole episode.
    let button = make_current(10, 14, "Button", true, true, 0);
    let (mut app, h) = follow_core(button, "follow_focus");
    app.start().unwrap();
    pump_until(&mut app, |app| app.ui_snapshot().pending_segments == 1);
    assert!(sent_to(&h).is_empty());
    assert!(
        app.review_recovery().unwrap().is_empty(),
        "held, not parked yet"
    );
    let outcome = app.stop().unwrap();
    assert!(sent_to(&h).is_empty(), "nothing may be typed");
    assert_eq!(app.ui_snapshot().pending_segments, 0);
    // Both sentences, in order, in one recovery entry.
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["First sentence. Second one.".to_string()]
    );
    assert_eq!(outcome.finalized_text, "First sentence. Second one.");
    assert!(app.stop().unwrap().finalized_text == outcome.finalized_text);
    assert!(sent_to(&h).is_empty(), "repeated Stop types nothing");
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn follow_focus_keeps_sentences_as_untyped_text_after_the_hold_time() {
    // No valid text field for longer than `injection.pending_hold_ms`: the
    // held sentences are not typed anywhere; they become untyped text
    // (recovery store) and the notice says how to copy them.
    let button = make_current(10, 14, "Button", true, true, 0);
    let (mut app, h) = build_core_full(
        button,
        MockFailures::default(),
        "live",
        two_sentence_script(),
        |config| {
            config.injection.target = "follow_focus".into();
            config.injection.pending_hold_ms = 100;
        },
    );
    app.start().unwrap();
    pump_until(&mut app, |app| {
        !app.review_recovery().unwrap().is_empty() && app.ui_snapshot().pending_segments == 0
    });
    assert!(sent_to(&h).is_empty(), "nothing may be typed");
    let snapshot = app.ui_snapshot();
    assert_eq!(
        snapshot.error_fa.as_deref(),
        Some(sones::ui::floating::untyped_text_message_fa())
    );
    assert!(snapshot.recovery_count >= 1);
    app.stop().unwrap();
    assert!(sent_to(&h).is_empty(), "Stop types nothing either");
    assert_eq!(
        app.review_recovery().unwrap().join(" "),
        "First sentence. Second one."
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn follow_focus_with_hold_zero_waits_until_stop() {
    let button = make_current(10, 14, "Button", true, true, 0);
    let (mut app, h) = build_core_full(
        button,
        MockFailures::default(),
        "live",
        two_sentence_script(),
        |config| {
            config.injection.target = "follow_focus".into();
            config.injection.pending_hold_ms = 0;
        },
    );
    app.start().unwrap();
    pump_until(&mut app, |app| app.ui_snapshot().pending_segments >= 1);
    std::thread::sleep(Duration::from_millis(150));
    for _ in 0..10 {
        app.pump_audio().unwrap();
        app.pump_live().unwrap();
    }
    assert!(app.review_recovery().unwrap().is_empty(), "still held");
    app.stop().unwrap();
    assert!(sent_to(&h).is_empty());
    assert_eq!(
        app.review_recovery().unwrap().join(" "),
        "First sentence. Second one."
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn follow_focus_delivers_held_sentences_once_a_text_field_is_focused() {
    let password = make_current(10, 13, "Edit", true, true, ES_PASSWORD);
    let (mut app, h) = follow_core(password, "follow_focus");
    app.start().unwrap();
    pump_until(&mut app, |app| app.ui_snapshot().pending_segments == 1);
    // The user clicks a normal text field; no new sentence is needed.
    *h.focus.lock().unwrap() = make_current(10, 11, "Edit", true, true, 0);
    *h.user_input.lock().unwrap() = true;
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    assert_eq!(app.ui_snapshot().pending_segments, 0);
    app.stop().unwrap();
    assert_eq!(
        sent_to(&h),
        vec![
            (11, "First sentence.".to_string()),
            (11, " Second one.".to_string()),
        ]
    );
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn locked_target_is_unchanged_by_a_focus_move() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = follow_core(first, "locked");
    *h.after_send.lock().unwrap() = Some(make_current(10, 12, "Edit", true, true, 0));
    app.start().unwrap();
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    app.stop().unwrap();
    assert_eq!(sent_to(&h), vec![(11, "First sentence.".to_string())]);
    let recovered = app.review_recovery().unwrap();
    assert_eq!(recovered.len(), 1, "{recovered:?}");
    assert_eq!(recovered[0].trim(), "Second one.");
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn follow_focus_password_field_at_start_is_never_typed_into() {
    let password = make_current(10, 13, "Edit", true, true, ES_PASSWORD);
    let (mut app, h) = follow_core(password, "follow_focus");
    app.start().unwrap();
    pump_until(&mut app, |app| app.ui_snapshot().pending_segments == 1);
    app.stop().unwrap();
    assert!(sent_to(&h).is_empty());
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["First sentence. Second one.".to_string()]
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

// ---------------------------------------------------------------------------
// Step 2: window binding (follow_focus re-binds only at a sentence boundary,
// only to a valid target the user explicitly chose)
// ---------------------------------------------------------------------------

/// UI Automation facts of an editable browser/Word-style text field.
fn editable_uia() -> UiaFacts {
    UiaFacts {
        control_type: sones::injection::UIA_EDIT,
        is_password: false,
        enabled: true,
        keyboard_focusable: true,
        value_read_only: Some(false),
        text_read_only: None,
    }
}

/// A browser text field: one shared render HWND, told apart by its UI
/// Automation element id.
fn browser_field(element: &str) -> CurrentFocus {
    make_current(40, 41, "Chrome_RenderWidgetHostHWND", true, true, 0)
        .with_process(4000, "chrome.exe")
        .with_uia(element, Some(editable_uia()))
}

#[test]
fn focus_steal_without_a_click_holds_the_sentence_in_recovery() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = follow_core(first, "follow_focus");
    // A pop-up text field takes focus on its own: no user input.
    *h.after_send.lock().unwrap() = Some(make_current(70, 71, "Edit", true, true, 0));
    app.start().unwrap();
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    app.stop().unwrap();
    assert_eq!(
        sent_to(&h),
        vec![(11, "First sentence.".to_string())],
        "nothing may be typed into a window the user did not choose"
    );
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["Second one.".to_string()]
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn window_switch_mid_sentence_holds_that_sentence_and_never_types_it_elsewhere() {
    // The second sentence is already being spoken (provisional words) when
    // the first one is typed; the user then clicks another window.
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![
                AsrEvent::Committed(vec![word("First", 0.0, 0.3), word("sentence.", 0.3, 0.6)]),
                AsrEvent::Partial {
                    open: vec![word("Second", 0.7, 0.9)],
                    tail: vec![],
                },
            ],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("Second", 0.7, 0.9),
            word("one.", 0.9, 1.1),
        ])])
        .build_factory(&["en"]);
    let first = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = build_core_full(first, MockFailures::default(), "live", script, |config| {
        config.injection.target = "follow_focus".into()
    });
    app.start().unwrap();
    pump_until(&mut app, |app| {
        !sent_to(&h).is_empty() && !app.ui_snapshot().provisional_text.is_empty()
    });
    // Mid-sentence: the user clicks a text field in another window.
    *h.focus.lock().unwrap() = make_current(20, 21, "Edit", true, true, 0);
    *h.user_input.lock().unwrap() = true;
    app.stop().unwrap();
    assert_eq!(
        sent_to(&h),
        vec![(11, "First sentence.".to_string())],
        "the sentence bound to window 10 must not be typed into window 20"
    );
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["Second one.".to_string()]
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn explicit_click_rebinds_at_the_next_sentence_boundary_across_windows() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = follow_core(first, "follow_focus");
    // After sentence 1 the user clicks a text field in another window.
    *h.after_send.lock().unwrap() = Some(
        make_current(
            20,
            21,
            "WindowsForms10.EDIT.app.0.141b42a_r9_ad1",
            true,
            true,
            0,
        )
        .with_process(2000, "emr.exe")
        .with_uia("42.2000.7", Some(editable_uia())),
    );
    *h.user_input.lock().unwrap() = true;
    app.start().unwrap();
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    app.stop().unwrap();
    assert_eq!(
        sent_to(&h),
        vec![
            (11, "First sentence.".to_string()),
            (21, "Second one.".to_string()),
        ]
    );
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn another_field_of_the_same_browser_page_is_a_different_target() {
    let (mut app, h) = follow_core(browser_field("42.4000.1"), "follow_focus");
    // Focus moves to another field of the same page (same HWND) without
    // a click: the element id differs, so the sentence is held.
    *h.after_send.lock().unwrap() = Some(browser_field("42.4000.2"));
    app.start().unwrap();
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    app.stop().unwrap();
    assert_eq!(sent_to(&h), vec![(41, "First sentence.".to_string())]);
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["Second one.".to_string()]
    );
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn uia_editable_browser_field_receives_live_text() {
    let (mut app, h) = follow_core(browser_field("42.4000.1"), "follow_focus");
    app.start().unwrap();
    pump_until(&mut app, |_| !sent_to(&h).is_empty());
    app.stop().unwrap();
    assert_eq!(
        sent_to(&h),
        vec![
            (41, "First sentence.".to_string()),
            (41, " Second one.".to_string()),
        ]
    );
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[test]
fn unsafe_targets_are_never_typed_into() {
    let mut password_uia = editable_uia();
    password_uia.is_password = true;
    let read_only = UiaFacts {
        value_read_only: Some(true),
        ..editable_uia()
    };
    for (name, focus) in [
        (
            "uia password",
            browser_field("42.4000.3").with_uia("42.4000.3", Some(password_uia.clone())),
        ),
        (
            "read-only page",
            browser_field("42.4000.4").with_uia("42.4000.4", Some(read_only.clone())),
        ),
        (
            "browser without uia facts",
            browser_field("").with_uia("", None),
        ),
        (
            "denied terminal",
            make_current(50, 51, "Edit", true, true, 0).with_process(5000, "cmd.exe"),
        ),
        (
            "elevated window",
            make_current(60, 61, "Edit", true, true, 0)
                .with_process(6000, "regedit.exe")
                .with_elevated(true),
        ),
    ] {
        let (mut app, h) = follow_core(focus, "follow_focus");
        app.start().unwrap();
        pump_until(&mut app, |app| app.ui_snapshot().pending_segments == 1);
        app.stop().unwrap();
        assert!(
            sent_to(&h).is_empty(),
            "{name}: typed into an unsafe target"
        );
        assert_eq!(
            app.review_recovery().unwrap(),
            vec!["First sentence. Second one.".to_string()],
            "{name}"
        );
        let _ = std::fs::remove_dir_all(&h.dir);
    }
}

#[test]
fn input_level_is_metered_while_listening_and_dc_is_removed_before_asr() {
    // The mock microphone delivers a constant 0.25 (a pure DC offset,
    // -12 dBFS). With the front-end off the meter reads it as-is; with the
    // default DC removal + high-pass it is filtered out before ASR and the
    // meter reads far lower.
    for (highpass, check) in [
        (
            false,
            (|db: i16| (-13..=-11).contains(&db)) as fn(i16) -> bool,
        ),
        (true, (|db: i16| db < -20) as fn(i16) -> bool),
    ] {
        let focus = make_current(10, 11, "Edit", true, true, 0);
        let (mut app, _sent, _focus, dir, _fail) = build_core_cfg(
            focus,
            MockFailures::default(),
            "on_stop",
            sentences_script(),
            |config| config.audio.highpass = highpass,
        );
        assert_eq!(app.ui_snapshot().input_level_db, None, "idle: no meter");
        app.start().unwrap();
        pump_until(&mut app, |app| app.ui_snapshot().input_level_db.is_some());
        let level = app.ui_snapshot().input_level_db.unwrap();
        assert!(check(level), "highpass={highpass}: level {level} dBFS");
        app.stop().unwrap();
        let snap = app.ui_snapshot();
        assert_eq!(snap.input_level_db, None, "stopped: no meter");
        assert_eq!(snap.input_warning, None);
        let _ = std::fs::remove_dir_all(dir);
    }
}

// ---------------------------------------------------------------------------
// injection.mode = "streaming" (processed text typed while speaking,
// append-only, bound to the sentence's window + control)
// ---------------------------------------------------------------------------

fn field(handles: &Handles) -> String {
    handles.field.lock().unwrap().clone()
}

fn streaming_core(
    focus: CurrentFocus,
    script: sones::dictation::EngineFactory,
) -> (ApplicationCore<MockHost, FakeInjection>, Handles) {
    build_core_full(
        focus,
        MockFailures::default(),
        "streaming",
        script,
        |config| {
            config.processing.enabled = true;
            config.injection.stream_stable_ms = 100;
        },
    )
}

/// `streaming_core` with the opt-in bilingual term style
/// (`processing.term_style = "bilingual"`; the default is "replace").
fn streaming_core_bilingual(
    focus: CurrentFocus,
    script: sones::dictation::EngineFactory,
) -> (ApplicationCore<MockHost, FakeInjection>, Handles) {
    build_core_full(
        focus,
        MockFailures::default(),
        "streaming",
        script,
        |config| {
            config.processing.enabled = true;
            config.processing.term_style = "bilingual".into();
            config.injection.stream_stable_ms = 100;
        },
    )
}

fn aspirin_while_open_script() -> sones::dictation::EngineFactory {
    ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("بیمار", 0.0, 0.3), word("آسپرین", 0.3, 0.6)],
                tail: vec![word("مصرف", 0.6, 0.9)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("بیمار", 0.0, 0.3),
            word("آسپرین", 0.3, 0.6),
            word("مصرف", 0.6, 0.9),
            word("کرد.", 0.9, 1.1),
        ])])
        .build_factory(&["fa"])
}

#[test]
fn streaming_types_processed_text_before_the_sentence_is_final_and_only_appends() {
    // Default term style ("replace"): the English term alone.
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = streaming_core(focus, aspirin_while_open_script());
    app.start().unwrap();
    // The term reaches the field while the sentence is open; the newest
    // word waits (it may still be part of a term or a number).
    pump_until(&mut app, |_| field(&h).contains("aspirin"));
    assert_eq!(field(&h), "بیمار aspirin");
    app.stop().unwrap();
    // The commit only appends the rest.
    assert_eq!(field(&h), "بیمار aspirin مصرف کرد.");
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_bilingual_types_the_gloss_before_the_sentence_is_final() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = streaming_core_bilingual(focus, aspirin_while_open_script());
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("(aspirin)"));
    assert_eq!(field(&h), "بیمار آسپرین (aspirin)");
    app.stop().unwrap();
    // The commit only appends the rest.
    assert_eq!(field(&h), "بیمار آسپرین (aspirin) مصرف کرد.");
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_holds_back_numbers_until_they_are_final_and_never_erases() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("دما", 0.0, 0.3), word("\u{06F3}\u{06F7}", 0.3, 0.6)],
                tail: vec![],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("دما", 0.0, 0.3),
            word("\u{06F3}\u{06F7}", 0.3, 0.6),
        ])])
        .build_factory(&["fa"]);
    let (mut app, h) = streaming_core(focus, script);
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("دما"));
    // Persian digits are never typed raw: the number waits for the commit
    // and is typed once, already ASCII.
    assert!(!field(&h).contains('\u{06F3}'), "{:?}", field(&h));
    app.stop().unwrap();
    assert_eq!(field(&h), "دما 37.");
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_window_switch_mid_sentence_stops_typing_and_parks_the_rest() {
    let first = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("one", 0.0, 0.3), word("two", 0.3, 0.6)],
                tail: vec![word("three", 0.6, 0.9)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("one", 0.0, 0.3),
            word("two", 0.3, 0.6),
            word("three", 0.6, 0.9),
            word("four.", 0.9, 1.1),
        ])])
        .build_factory(&["en"]);
    let (mut app, h) = streaming_core(first, script);
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("two"));
    // Mid-sentence the user clicks a text field in another window: even an
    // explicit click never moves the open sentence there.
    *h.focus.lock().unwrap() = make_current(20, 21, "Edit", true, true, 0);
    *h.user_input.lock().unwrap() = true;
    for _ in 0..40 {
        app.pump_audio().unwrap();
        app.pump_live().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    app.stop().unwrap();
    assert!(
        sent_to(&h).iter().all(|(focus, _)| *focus == 11),
        "typed into the window the user switched to: {:?}",
        sent_to(&h)
    );
    // Nothing typed was erased, nothing more was typed into window 10, and
    // the rest of the sentence waits in the recovery store.
    assert_eq!(field(&h), "one two");
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["three four.".to_string()]
    );
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_never_types_into_a_password_field() {
    let mut password_uia = editable_uia();
    password_uia.is_password = true;
    let focus = browser_field("42.4000.9").with_uia("42.4000.9", Some(password_uia));
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("one", 0.0, 0.3), word("two", 0.3, 0.6)],
                tail: vec![word("three", 0.6, 0.9)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("one", 0.0, 0.3),
            word("two", 0.3, 0.6),
            word("three.", 0.6, 0.9),
        ])])
        .build_factory(&["en"]);
    let (mut app, h) = streaming_core(focus, script);
    app.start().unwrap();
    for _ in 0..80 {
        app.pump_audio().unwrap();
        app.pump_live().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    app.stop().unwrap();
    assert!(sent_to(&h).is_empty(), "{:?}", sent_to(&h));
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["one two three.".to_string()]
    );
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_bilingual_term_next_to_a_dose_keeps_digits_and_units() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![
                    word("آسپرین", 0.0, 0.3),
                    word("\u{06F8}\u{06F0}", 0.3, 0.6),
                    word("میلی", 0.6, 0.8),
                    word("گرم", 0.8, 1.0),
                ],
                tail: vec![word("روزانه", 1.0, 1.2)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("آسپرین", 0.0, 0.3),
            word("\u{06F8}\u{06F0}", 0.3, 0.6),
            word("میلی", 0.6, 0.8),
            word("گرم", 0.8, 1.0),
            word("روزانه.", 1.0, 1.2),
        ])])
        .build_factory(&["fa"]);
    let (mut app, h) = streaming_core_bilingual(focus, script);
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("(aspirin)"));
    app.stop().unwrap();
    let text = field(&h);
    // The gloss never touches the dose: digits ASCII, unit as dictated.
    assert_eq!(text, "آسپرین (aspirin) 80 میلی گرم روزانه.");
    assert!(app.review_recovery().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(h.dir);
}

// ---------------------------------------------------------------------------
// streaming correction (`injection.stream_correction`): the final sentence
// differs from what was typed while speaking
// ---------------------------------------------------------------------------

/// The recognizer first hears «alpha bravo» (+ «charlie» still growing),
/// then commits «alpha brave charlie.»: the typed word «bravo» is wrong.
fn diverging_script() -> sones::dictation::EngineFactory {
    ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("alpha", 0.0, 0.3), word("bravo", 0.3, 0.6)],
                tail: vec![word("charlie", 0.6, 0.9)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("alpha", 0.0, 0.3),
            word("brave", 0.3, 0.6),
            word("charlie.", 0.6, 0.9),
        ])])
        .build_factory(&["en"])
}

/// Streaming core with the text pipeline off (the typed text is exactly
/// the recognizer's words) and a config tweak.
fn correction_core(
    focus: CurrentFocus,
    script: sones::dictation::EngineFactory,
    tweak: impl FnOnce(&mut Config),
) -> (ApplicationCore<MockHost, FakeInjection>, Handles) {
    build_core_full(
        focus,
        MockFailures::default(),
        "streaming",
        script,
        |config| {
            config.injection.stream_stable_ms = 100;
            tweak(config);
        },
    )
}

fn erased(h: &Handles) -> Vec<(WindowId, usize)> {
    h.erased.lock().unwrap().clone()
}

#[test]
fn streaming_divergence_erases_only_its_own_tail_and_types_the_final_sentence() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = correction_core(focus, diverging_script(), |_| {});
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("bravo"));
    assert_eq!(field(&h), "alpha bravo");
    app.stop().unwrap();
    // Only «bravo» (5 characters Sones typed) was erased, in the bound
    // field; the final sentence is in the field and nothing was parked.
    assert_eq!(field(&h), "alpha brave charlie.");
    assert_eq!(erased(&h), vec![(11, 5)]);
    assert!(app.review_recovery().unwrap().is_empty());
    assert!(
        app.ui_snapshot().error_fa.is_none(),
        "a correction is not an error: {:?}",
        app.ui_snapshot().error_fa
    );
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_divergence_after_user_input_never_erases_and_never_duplicates() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = correction_core(focus, diverging_script(), |_| {});
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("bravo"));
    // The user typed into the field mid-sentence.
    h.field.lock().unwrap().push('X');
    *h.user_input.lock().unwrap() = true;
    app.stop().unwrap();
    assert!(
        erased(&h).is_empty(),
        "erased after user input: {:?}",
        erased(&h)
    );
    // Nothing is erased and nothing more is typed (no duplicate words);
    // the final sentence is kept as untyped text with a review notice.
    assert_eq!(field(&h), "alpha bravoX");
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["alpha brave charlie.".to_string()]
    );
    assert!(app.ui_snapshot().error_fa.is_some());
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_divergence_after_a_window_switch_goes_to_recovery() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = correction_core(focus, diverging_script(), |_| {});
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("bravo"));
    *h.focus.lock().unwrap() = make_current(20, 21, "Edit", true, true, 0);
    *h.user_input.lock().unwrap() = true;
    app.stop().unwrap();
    assert!(erased(&h).is_empty(), "{:?}", erased(&h));
    assert!(
        sent_to(&h).iter().all(|(focus, _)| *focus == 11),
        "typed into the other window: {:?}",
        sent_to(&h)
    );
    assert_eq!(field(&h), "alpha bravo");
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["alpha brave charlie.".to_string()]
    );
    // The button's badge counts it; clearing empties it.
    assert_eq!(app.ui_snapshot().recovery_count, 1);
    app.clear_recovery().unwrap();
    assert_eq!(app.ui_snapshot().recovery_count, 0);
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_divergence_in_a_field_that_became_a_password_field_erases_nothing() {
    let start = browser_field("42.4000.9");
    let (mut app, h) = correction_core(start, diverging_script(), |_| {});
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("bravo"));
    let mut password_uia = editable_uia();
    password_uia.is_password = true;
    *h.focus.lock().unwrap() = browser_field("42.4000.9").with_uia("42.4000.9", Some(password_uia));
    app.stop().unwrap();
    assert!(erased(&h).is_empty(), "{:?}", erased(&h));
    assert_eq!(field(&h), "alpha bravo", "nothing more typed");
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["alpha brave charlie.".to_string()]
    );
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_divergence_longer_than_the_cap_types_nothing_more() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = correction_core(focus, diverging_script(), |config| {
        config.injection.stream_max_backspace = 4;
    });
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("bravo"));
    app.stop().unwrap();
    assert!(erased(&h).is_empty(), "{:?}", erased(&h));
    assert_eq!(field(&h), "alpha bravo");
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["alpha brave charlie.".to_string()]
    );
    assert!(app.ui_snapshot().error_fa.is_some());
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_append_mode_never_erases() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let (mut app, h) = correction_core(focus, diverging_script(), |config| {
        config.injection.stream_correction = "append".into();
    });
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("bravo"));
    app.stop().unwrap();
    assert!(erased(&h).is_empty(), "{:?}", erased(&h));
    assert_eq!(field(&h), "alpha bravo");
    assert_eq!(
        app.review_recovery().unwrap(),
        vec!["alpha brave charlie.".to_string()]
    );
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn streaming_numbers_and_negations_are_never_typed_early_so_never_erased() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    // While speaking the recognizer hears «dose 80 mg daily»; the commit
    // says «doze 90 mg not daily.»: the number changed and a word before it.
    let script = ScriptedEngine::builder()
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![
                    word("dose", 0.0, 0.3),
                    word("80", 0.3, 0.6),
                    word("mg", 0.6, 0.8),
                    word("daily", 0.8, 1.0),
                ],
                tail: vec![word("today", 1.0, 1.2)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("doze", 0.0, 0.3),
            word("90", 0.3, 0.6),
            word("mg", 0.6, 0.8),
            word("not", 0.8, 0.9),
            word("daily.", 0.9, 1.0),
        ])])
        .build_factory(&["en"]);
    let (mut app, h) = correction_core(focus, script, |_| {});
    app.start().unwrap();
    pump_until(&mut app, |_| field(&h).contains("dose"));
    for _ in 0..40 {
        app.pump_audio().unwrap();
        app.pump_live().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Streaming paused before the number: nothing after it was typed.
    assert_eq!(field(&h), "dose");
    app.stop().unwrap();
    assert_eq!(field(&h), "doze 90 mg not daily.");
    // Only the streamed word «dose» was erased; the number never was.
    assert_eq!(erased(&h), vec![(11, 4)]);
    let _ = std::fs::remove_dir_all(h.dir);
}

#[test]
fn implausible_vital_sign_shows_a_review_notice_and_types_the_text_unchanged() {
    let focus = make_current(10, 11, "Edit", true, true, 0);
    let script = ScriptedEngine::builder()
        .finish_with(vec![AsrEvent::Committed(vec![
            word("SpO2", 0.0, 0.3),
            word("7", 0.3, 0.6),
            word("درصد.", 0.6, 0.9),
        ])])
        .build_factory(&["fa"]);
    let (mut app, sent, _focus, dir, _fail) =
        build_core_cfg(focus, MockFailures::default(), "live", script, |config| {
            config.processing.enabled = true
        });
    app.start().unwrap();
    app.stop().unwrap();
    // The number is typed exactly as recognized; only a notice is shown.
    assert!(typed(&sent).contains('7'), "{}", typed(&sent));
    let notice = app.ui_snapshot().error_fa.expect("review notice");
    assert!(
        notice.contains("SpO2") && notice.contains("بازبینی"),
        "{notice}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
