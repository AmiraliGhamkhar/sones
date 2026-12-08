//! Phase 4 acceptance: the **entire dictation lifecycle** runs through
//! automated tests with fake audio input and deterministic ASR event
//! fixtures (no real models, no devices, no network).
//!
//! Every test drives `DictationController` with:
//! * fake audio = plain `f32` frame slices pushed through the capture
//!   contract (`AudioProducer::push_frames`), and
//! * deterministic ASR events = [`sones::dictation::fixtures`] scripted
//!   engines keyed on received frame counts (plus a `ManualClock` so
//!   endpointing timers need no real sleeps).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use sones::asr::AsrEvent;
use sones::asr::model_assets::ModelCapabilities;
use sones::dictation::fixtures::{ManualClock, ScriptedEngine, joined_word, word};
use sones::dictation::{
    BoundaryKind, Clock, DictationController, DictationSpec, DictationState, EouPolicy, StopPolicy,
};
use sones::error::SessionError;

const WAIT: Duration = Duration::from_secs(10);

fn spec(factory: sones::dictation::EngineFactory, clock: Arc<dyn Clock>) -> DictationSpec {
    DictationSpec {
        engine_factory: factory,
        queue_capacity_frames: 8192,
        eou_policy: EouPolicy::Signal,
        eou_min_p: 0.8,
        silence_fallback_ms: 1600,
        force_silence_fallback: false,
        capabilities: ModelCapabilities { eou_head: true },
        transcript_max_words: 10_000,
        clock,
    }
}

fn clock() -> Arc<dyn Clock> {
    ManualClock::new()
}

/// Push exactly `frames` frames of fake audio (in capture-sized chunks).
fn drive(c: &DictationController, frames: u64) {
    let chunk = vec![0.05f32; 256];
    let mut sent = 0u64;
    while sent < frames {
        let n = ((frames - sent) as usize).min(256);
        c.push_audio(&chunk[..n]);
        sent += n as u64;
    }
}

fn wait_processed(c: &DictationController, want: u64) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if c.status().processed_frames >= want {
            return true;
        }
        thread::sleep(Duration::from_millis(2));
    }
    c.status().processed_frames >= want
}

fn wait_true(c: &DictationController, mut f: impl FnMut(&DictationController) -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if f(c) {
            return true;
        }
        thread::sleep(Duration::from_millis(2));
    }
    f(c)
}

// ---------------------------------------------------------------- 1 ---

#[test]
fn t01_start_stop_lifecycle_with_fake_audio_and_fixtures() {
    let factory = ScriptedEngine::builder()
        .on_frames(
            1000,
            vec![AsrEvent::Partial {
                open: vec![word("hello", 0.2, 0.5)],
                tail: vec![word("world", 0.6, 0.9)],
            }],
        )
        .finish_with(vec![AsrEvent::Committed(vec![
            word("hello", 0.2, 0.5),
            word("world", 0.6, 0.9),
        ])])
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));

    assert_eq!(c.status().state, DictationState::Idle);
    c.start().unwrap();
    assert!(matches!(
        c.status().state,
        DictationState::Starting | DictationState::Listening
    ));
    assert!(c.wait_until(DictationState::Listening, WAIT));

    drive(&c, 2000);
    assert!(wait_processed(&c, 2000));
    let snap = c.transcript();
    assert_eq!(snap.committed.len(), 0, "nothing final yet");
    assert_eq!(snap.provisional.len(), 2, "open hypothesis visible");

    let report = c.stop(StopPolicy::Finalize).unwrap();
    assert_eq!(report.state, DictationState::Stopped);
    assert_eq!(report.policy, StopPolicy::Finalize);
    assert_eq!(report.pushed_frames, 2000);
    assert_eq!(report.processed_frames, 2000, "Finalize drains the queue");
    assert_eq!(report.discarded_frames, 0);
    assert_eq!(report.events, 2, "1 partial + 1 finish batch");

    let snap = c.transcript();
    assert!(snap.finished);
    assert_eq!(
        snap.committed,
        vec![word("hello", 0.2, 0.5), word("world", 0.6, 0.9)]
    );
    assert!(snap.provisional.is_empty(), "sealed");
    assert!(!c.status().worker_alive, "stop() joins the worker");

    // After stop the capture gate is closed: pushes are counted, dropped.
    let dropped = c.push_audio(&[0.0; 100]);
    assert_eq!(dropped, 100);
    assert_eq!(c.status().state, DictationState::Stopped);
}

// ---------------------------------------------------------------- 2 ---

#[test]
fn t02_rapid_repeated_start_stop_cycles_are_deterministic() {
    let factory = ScriptedEngine::builder()
        .on_frames(200, vec![AsrEvent::Language("en".into())])
        .finish_with(vec![AsrEvent::Committed(vec![word("w", 0.0, 0.1)])])
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));

    for cycle in 0..8 {
        c.start().unwrap();
        assert!(
            c.wait_until(DictationState::Listening, WAIT),
            "cycle {cycle}"
        );
        drive(&c, 500);
        let report = c.stop(StopPolicy::Finalize).unwrap();
        assert_eq!(report.state, DictationState::Stopped);
        assert_eq!(report.pushed_frames, report.processed_frames);
        assert_eq!(report.committed_words, 1, "fresh transcript per episode");
        assert_eq!(c.transcript().committed.len(), 1);
    }
    let st = c.status();
    assert_eq!(st.episodes, 8);
    assert!(!st.worker_alive);
    assert!(st.dropped_frames == 0);
}

// ---------------------------------------------------------------- 3 ---

#[test]
fn t03_partial_then_commit_never_duplicates_or_loses_words() {
    let factory = ScriptedEngine::builder()
        .on_frames(
            800,
            vec![AsrEvent::Partial {
                open: vec![word("salam", 0.0, 0.4)],
                tail: vec![word("man", 0.5, 0.8)],
            }],
        )
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![
                word("salam", 0.0, 0.4),
                word("man", 0.5, 0.8),
                joined_word("khastam", 0.8, 1.2),
            ])],
        )
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1600);
    assert!(wait_processed(&c, 1600));
    assert!(wait_true(&c, |c| c.transcript().committed.len() == 3));
    let snap = c.transcript();
    assert!(
        snap.provisional.is_empty(),
        "commit trims the partial overlap"
    );
    assert_eq!(
        snap.committed,
        vec![
            word("salam", 0.0, 0.4),
            word("man", 0.5, 0.8),
            joined_word("khastam", 0.8, 1.2)
        ],
        "each word exactly once, in order, with timestamps"
    );
    c.stop(StopPolicy::Finalize).unwrap();
}

// ---------------------------------------------------------------- 4 ---

#[test]
fn t04_replace_rewrites_all_committed_words_per_tinyasr_semantics() {
    let factory = ScriptedEngine::builder()
        .on_frames(
            800,
            vec![AsrEvent::Committed(vec![
                word("old", 0.0, 0.3),
                word("text", 0.4, 0.7),
            ])],
        )
        .on_frames(
            1600,
            vec![AsrEvent::Partial {
                open: vec![word("old", 0.0, 0.3)],
                tail: vec![word("new", 0.4, 0.6)],
            }],
        )
        .finish_with(vec![AsrEvent::Replaced(vec![
            word("old", 0.0, 0.3),
            word("new", 0.4, 0.6),
            joined_word("word", 0.6, 0.9),
        ])])
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1600);
    assert!(wait_processed(&c, 1600));
    assert_eq!(c.transcript().committed.len(), 2, "pre-replace commit");
    c.stop(StopPolicy::Finalize).unwrap();
    let snap = c.transcript();
    assert_eq!(
        snap.committed,
        vec![
            word("old", 0.0, 0.3),
            word("new", 0.4, 0.6),
            joined_word("word", 0.6, 0.9)
        ],
        "Replace rewrites ALL committed words"
    );
    assert!(snap.provisional.is_empty());
    assert!(snap.finished);
}

// ---------------------------------------------------------------- 5 ---

#[test]
fn t05_replayed_commit_segments_never_duplicate_final_words() {
    let dup = || word("salām", 0.0, 0.4);
    let factory = ScriptedEngine::builder()
        .on_frames(400, vec![AsrEvent::Committed(vec![dup()])])
        .on_frames(800, vec![AsrEvent::Committed(vec![dup()])]) // replayed span
        .on_frames(
            1200,
            vec![AsrEvent::Committed(vec![dup(), word("man", 0.5, 0.9)])],
        )
        .on_frames(
            1600,
            vec![AsrEvent::Committed(vec![
                word("very", 1.0, 1.2),
                word("very", 1.3, 1.5),
            ])],
        )
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1600);
    assert!(wait_processed(&c, 1600));
    assert!(wait_true(&c, |c| c.transcript().committed.len() == 4));
    let snap = c.transcript();
    assert_eq!(
        snap.committed,
        vec![
            dup(),
            word("man", 0.5, 0.9),
            word("very", 1.0, 1.2),
            word("very", 1.3, 1.5)
        ],
        "identical (span,text) replayed -> once; same text different spans preserved"
    );
    c.stop(StopPolicy::Finalize).unwrap();
}

// ---------------------------------------------------------------- 6 ---

#[test]
fn t06_word_order_and_timestamps_are_preserved() {
    let factory = ScriptedEngine::builder()
        .on_frames(
            500,
            vec![AsrEvent::Committed(vec![
                word("a", 0.10, 0.20),
                word("b", 0.30, 0.45),
            ])],
        )
        .on_frames(1000, vec![AsrEvent::Committed(vec![word("c", 0.60, 0.90)])])
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1000);
    assert!(wait_processed(&c, 1000));
    assert!(wait_true(&c, |c| c.transcript().committed.len() == 3));
    let snap = c.transcript();
    assert_eq!(
        snap.committed
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end))
            .collect::<Vec<_>>(),
        vec![("a", 0.10, 0.20), ("b", 0.30, 0.45), ("c", 0.60, 0.90)]
    );
    c.stop(StopPolicy::Finalize).unwrap();
}

// ---------------------------------------------------------------- 7 ---

#[test]
fn t07_eou_record_policy_is_diagnostics_only() {
    let factory = ScriptedEngine::builder()
        .on_frames(1000, vec![AsrEvent::EndOfTurn { at: 0.5, p: 0.95 }])
        .build_factory(&["en"]);
    let mut s = spec(factory, clock());
    s.eou_policy = EouPolicy::Record;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1000);
    assert!(wait_processed(&c, 1000));
    assert!(wait_true(&c, |c| !c.transcript().end_of_turns.is_empty()));
    let st = c.status();
    assert_eq!(st.utterance_boundaries, 0, "Record: no session signal");
    assert_eq!(st.state, DictationState::Listening, "never auto-stops");
    assert_eq!(
        c.transcript().end_of_turns,
        vec![(0.5, 0.95)],
        "diagnostics kept"
    );
    c.stop(StopPolicy::Finalize).unwrap();
}

#[test]
fn t08_eou_signal_policy_surfaces_boundary_without_stopping() {
    let factory = ScriptedEngine::builder()
        .on_frames(1000, vec![AsrEvent::EndOfTurn { at: 0.5, p: 0.95 }])
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1000);
    assert!(wait_processed(&c, 1000));
    assert!(wait_true(&c, |c| c.status().utterance_boundaries == 1));
    let st = c.status();
    assert_eq!(st.last_boundary, Some(BoundaryKind::EndOfUtterance));
    assert_eq!(st.state, DictationState::Listening);
    c.stop(StopPolicy::Finalize).unwrap();
}

#[test]
fn t09_eou_auto_stop_ends_episode_only_above_threshold() {
    // p = 0.95 >= 0.8 -> ends the episode.
    let factory = ScriptedEngine::builder()
        .on_frames(1000, vec![AsrEvent::EndOfTurn { at: 0.5, p: 0.95 }])
        .finish_with(vec![AsrEvent::Committed(vec![word("done", 0.0, 0.2)])])
        .build_factory(&["en"]);
    let mut s = spec(factory, clock());
    s.eou_policy = EouPolicy::AutoStop;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1000);
    assert!(c.wait_until(DictationState::Stopped, WAIT), "auto-stop");
    assert!(c.transcript().finished, "finalize ran (sealed transcript)");
    assert_eq!(c.transcript().committed.len(), 1, "finish events flushed");
    let report = c.stop(StopPolicy::Finalize).unwrap(); // idempotent
    assert_eq!(report.state, DictationState::Stopped);

    // p = 0.5 < 0.8 -> keeps listening.
    let factory = ScriptedEngine::builder()
        .on_frames(1000, vec![AsrEvent::EndOfTurn { at: 0.5, p: 0.5 }])
        .build_factory(&["en"]);
    let mut s = spec(factory, clock());
    s.eou_policy = EouPolicy::AutoStop;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 1000);
    assert!(wait_processed(&c, 1000));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        c.status().state,
        DictationState::Listening,
        "below threshold"
    );
    assert_eq!(c.status().utterance_boundaries, 1, "signal still surfaced");
    c.stop(StopPolicy::Finalize).unwrap();
}

// ------------------------------------------------------- 8 ---

#[test]
fn t10_silence_fallback_only_for_models_without_eou_head() {
    // No EOU head (verified capability gap): fallback fires after the
    // configurable, measured silence — driven by the manual clock, no
    // real sleeping.
    let factory = ScriptedEngine::builder()
        .on_frames(500, vec![AsrEvent::Committed(vec![word("x", 0.0, 0.2)])])
        .build_factory(&["en"]);
    let clk = ManualClock::new();
    let mut s = spec(factory, clk.clone());
    s.capabilities = ModelCapabilities { eou_head: false };
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 500);
    assert!(wait_processed(&c, 500));
    clk.advance(1700); // >= 1600 ms of measured silence
    assert!(
        wait_true(&c, |c| c.status().utterance_boundaries >= 1),
        "silence fallback fires without an EOU head"
    );
    assert_eq!(
        c.status().last_boundary,
        Some(BoundaryKind::SilenceFallback)
    );
    assert_eq!(
        c.status().state,
        DictationState::Listening,
        "Signal: no stop"
    );
    c.stop(StopPolicy::Finalize).unwrap();

    // WITH an EOU head: no fallback ever (VAD/EOU preferred).
    let factory = ScriptedEngine::builder().build_factory(&["en"]);
    let clk = ManualClock::new();
    let mut s = spec(factory, clk.clone());
    s.capabilities = ModelCapabilities { eou_head: true };
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 100);
    assert!(wait_processed(&c, 100));
    clk.advance(60_000);
    thread::sleep(Duration::from_millis(60));
    assert_eq!(
        c.status().utterance_boundaries,
        0,
        "no silence fallback when the model has an EOU head"
    );
    c.stop(StopPolicy::Finalize).unwrap();

    // force_silence_fallback: explicit opt-in even with an EOU head.
    let factory = ScriptedEngine::builder().build_factory(&["en"]);
    let clk = ManualClock::new();
    let mut s = spec(factory, clk.clone());
    s.capabilities = ModelCapabilities { eou_head: true };
    s.force_silence_fallback = true;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 100);
    assert!(wait_processed(&c, 100));
    clk.advance(1700);
    assert!(wait_true(&c, |c| c.status().utterance_boundaries >= 1));
    assert_eq!(
        c.status().last_boundary,
        Some(BoundaryKind::SilenceFallback)
    );
    c.stop(StopPolicy::Finalize).unwrap();
}

#[test]
fn t11_silence_fallback_can_auto_stop_the_episode() {
    let factory = ScriptedEngine::builder().build_factory(&["en"]);
    let clk = ManualClock::new();
    let mut s = spec(factory, clk.clone());
    s.capabilities = ModelCapabilities { eou_head: false };
    s.eou_policy = EouPolicy::AutoStop;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 300);
    assert!(wait_processed(&c, 300));
    clk.advance(1700);
    assert!(
        c.wait_until(DictationState::Stopped, WAIT),
        "auto-stop episode on the fallback boundary"
    );
    assert!(c.transcript().finished);
    c.stop(StopPolicy::Finalize).unwrap();
}

// --------------------------------------------------------------- 9 ---

#[test]
fn t12_audio_loss_is_recoverable_and_pushes_gate_safely() {
    let factory = ScriptedEngine::builder()
        .finish_with(vec![AsrEvent::Committed(vec![word("ok", 0.0, 0.2)])])
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 300);
    assert!(wait_processed(&c, 300));

    c.note_audio_loss("device yanked");
    assert_eq!(c.status().state, DictationState::RecoverableError);
    assert_eq!(
        c.status().last_error.as_deref(),
        Some("device yanked"),
        "UI-independent error interface"
    );
    // Resources are kept: audio still queues while recoverable.
    let dropped = c.push_audio(&[0.0; 256]);
    assert_eq!(dropped, 0, "queue alive during recoverable error");
    drive(&c, 256);
    assert_eq!(c.status().dropped_frames, 0);

    c.resume().unwrap();
    assert_eq!(c.status().state, DictationState::Listening);
    assert!(wait_processed(&c, 812), "audio flows again after resume");
    let report = c.stop(StopPolicy::Finalize).unwrap();
    assert_eq!(report.state, DictationState::Stopped);
    assert_eq!(report.committed_words, 1);
}

// -------------------------------------------------------------- 10 ---

#[test]
fn t13_worker_failure_is_fatal_sealed_and_restartable() {
    let factory = ScriptedEngine::builder()
        .on_frames(500, vec![AsrEvent::Committed(vec![word("kept", 0.0, 0.3)])])
        .fail_at(1500, "engine exploded")
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 2000);
    assert!(
        wait_true(&c, |c| c.transcript().committed.len() == 1),
        "pre-failure commit delivered"
    );
    drive(&c, 100); // the next engine push sees the failure threshold
    assert!(
        c.wait_until(DictationState::FatalError, WAIT),
        "engine failure is fatal"
    );
    let st = c.status();
    assert_eq!(
        st.last_error.as_deref(),
        Some("engine runtime error: engine exploded"),
        "error surfaced without any UI"
    );
    let snap = c.transcript();
    assert!(snap.finished, "transcript sealed for recovery");
    assert_eq!(snap.committed, vec![word("kept", 0.0, 0.3)]);

    // Deterministic shutdown: stop() joins the dead worker.
    let report = c.stop(StopPolicy::Finalize).unwrap();
    assert_eq!(report.state, DictationState::FatalError);
    assert!(!c.status().worker_alive);

    // A fresh start() begins a clean episode (fresh engine from factory).
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 400);
    assert!(wait_processed(&c, 400));
    let report = c.stop(StopPolicy::Finalize).unwrap();
    assert_eq!(report.state, DictationState::Stopped);
}

// -------------------------------------------------------------- 11 ---

#[test]
fn t14_shutdown_during_active_transcription_finalize_drains_all() {
    let released = Arc::new(AtomicBool::new(false));
    let factory = ScriptedEngine::builder()
        .on_frames(100, vec![AsrEvent::Committed(vec![word("w", 0.0, 0.1)])])
        .hold_until_released(released.clone())
        .build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));

    // Prime: the worker pops these and then blocks inside engine.push.
    drive(&c, 8);
    assert!(wait_processed(&c, 8));
    // Now fake audio piles up behind the held engine.
    drive(&c, 4000);
    let releaser = {
        let released = released.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            released.store(true, Ordering::Relaxed);
        })
    };
    let report = c.stop(StopPolicy::Finalize).unwrap(); // stop mid-stream
    releaser.join().unwrap();

    assert_eq!(report.state, DictationState::Stopped);
    assert_eq!(
        report.processed_frames, report.pushed_frames,
        "Stop(Finalize) keeps every accepted frame — nothing lost"
    );
    assert_eq!(report.discarded_frames, 0);
    assert!(!c.status().worker_alive);
}

#[test]
fn t15_stop_discard_policy_drops_pending_audio_and_says_so() {
    let released = Arc::new(AtomicBool::new(false));
    let factory = ScriptedEngine::builder()
        .hold_until_released(released.clone())
        .build_factory(&["en"]);
    let mut s = spec(factory, clock());
    s.queue_capacity_frames = 512;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));

    // Prime: the worker pops these and then blocks inside engine.push.
    drive(&c, 8);
    assert!(wait_processed(&c, 8));
    // The held engine means the 512-frame queue now fills exactly; the
    // rest of these 4000 frames cannot fit (deterministic overflow).
    drive(&c, 4000);
    let releaser = {
        let released = released.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            released.store(true, Ordering::Relaxed);
        })
    };
    let report = c.stop(StopPolicy::Discard).unwrap();
    releaser.join().unwrap();

    assert_eq!(report.policy, StopPolicy::Discard);
    assert_eq!(
        report.discarded_frames, 512,
        "the exactly-full queue is discarded — and the report says how much"
    );
    assert_eq!(
        report.pushed_frames,
        report.processed_frames + report.discarded_frames,
        "every accepted frame is accounted for (processed or discarded)"
    );
    assert_eq!(
        report.dropped_frames,
        4000 - 512,
        "overflow dropped and counted"
    );
    assert_eq!(report.state, DictationState::Stopped);
}

// -------------------------------------------------------------- 12 ---

#[test]
fn t16_transcript_buffer_is_bounded_and_truncation_is_flagged() {
    let factory = ScriptedEngine::builder()
        .on_frames(
            500,
            vec![AsrEvent::Committed(vec![
                word("a", 0.0, 0.1),
                word("b", 0.1, 0.2),
                word("c", 0.2, 0.3),
                word("d", 0.3, 0.4),
                word("e", 0.4, 0.5),
            ])],
        )
        .finish_with(vec![AsrEvent::Replaced(vec![
            word("x", 0.0, 0.1),
            word("y", 0.1, 0.2),
            word("z", 0.2, 0.3),
            word("w", 0.3, 0.4),
            word("v", 0.4, 0.5),
        ])])
        .build_factory(&["en"]);
    let mut s = spec(factory, clock());
    s.transcript_max_words = 3;
    let mut c = DictationController::new(s);
    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    drive(&c, 500);
    assert!(wait_processed(&c, 500));
    assert!(wait_true(&c, |c| c.transcript().committed.len() == 3));
    assert_eq!(
        c.transcript().committed,
        vec![
            word("c", 0.2, 0.3),
            word("d", 0.3, 0.4),
            word("e", 0.4, 0.5)
        ],
        "newest words kept"
    );
    assert_eq!(
        c.transcript().truncated_words,
        2,
        "oldest dropped and counted"
    );
    c.stop(StopPolicy::Finalize).unwrap();
    let snap = c.transcript();
    assert_eq!(
        snap.committed,
        vec![
            word("z", 0.2, 0.3),
            word("w", 0.3, 0.4),
            word("v", 0.4, 0.5)
        ],
        "bound holds through Replace"
    );
    assert_eq!(snap.truncated_words, 4);
    assert!(snap.finished);
}

// -------------------------------------------------------------- 13 ---

#[test]
fn t17_invalid_transitions_are_rejected_without_corruption() {
    let factory = ScriptedEngine::builder().build_factory(&["en"]);
    let mut c = DictationController::new(spec(factory, clock()));

    // stop / resume from Idle.
    assert!(matches!(
        c.stop(StopPolicy::Finalize),
        Err(SessionError::InvalidTransition {
            operation: "stop",
            ..
        })
    ));
    assert!(matches!(
        c.resume(),
        Err(SessionError::InvalidTransition {
            operation: "resume",
            ..
        })
    ));

    c.start().unwrap();
    assert!(c.wait_until(DictationState::Listening, WAIT));
    // start while listening.
    assert!(matches!(
        c.start(),
        Err(SessionError::InvalidTransition {
            operation: "start",
            ..
        })
    ));
    // resume while listening.
    assert!(matches!(
        c.resume(),
        Err(SessionError::InvalidTransition {
            operation: "resume",
            ..
        })
    ));
    // State unchanged by the rejections.
    assert_eq!(c.status().state, DictationState::Listening);
    c.stop(StopPolicy::Finalize).unwrap();

    // start while finalizing/stopped-after-stop is fine (Stopped), but a
    // second stop is idempotent.
    let report = c.stop(StopPolicy::Discard).unwrap();
    assert_eq!(report.state, DictationState::Stopped);
}
