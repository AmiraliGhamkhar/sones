//! Deterministic fixtures for dictation lifecycle tests.
//!
//! * [`ScriptedEngine`] — an [`AsrEngine`] that replays a scripted event
//!   stream keyed on the number of audio frames it has received (fake
//!   audio in → deterministic events out; no model, no network).
//! * [`ManualClock`] — an injectable [`Clock`] so silence-endpointing
//!   timers are tested without real sleeps.
//! * [`word`] helpers — words with explicit text/spans for duplicate,
//!   order and timestamp assertions.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::asr::{AsrEngine, AsrEvent, Word};
use crate::error::AsrError;

use super::{Clock, EngineFactory};

/// Deterministic manual clock ([`Clock::now_ms`] moves only via
/// [`ManualClock::advance`]/[`ManualClock::set`]).
#[derive(Default)]
pub struct ManualClock {
    ms: AtomicU64,
}

impl ManualClock {
    /// A clock starting at 0.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Move time forward.
    pub fn advance(&self, ms: u64) {
        self.ms.fetch_add(ms, Ordering::Relaxed);
    }

    /// Set an absolute time.
    pub fn set(&self, ms: u64) {
        self.ms.store(ms, Ordering::Relaxed);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.ms.load(Ordering::Relaxed)
    }
}

/// A word with explicit text and span (order/timestamp fixtures).
pub fn word(text: &str, start: f32, end: f32) -> Word {
    Word {
        text: text.into(),
        start,
        end,
        join: false,
    }
}

/// A word that continues the previous one without a space.
pub fn joined_word(text: &str, start: f32, end: f32) -> Word {
    Word {
        join: true,
        ..word(text, start, end)
    }
}

/// One scripted emission point: when the engine has received
/// `at_frames` frames in total, it emits `events`.
#[derive(Debug, Clone)]
pub struct ScriptStep {
    /// Total frames received at (or before) which the events fire.
    pub at_frames: u64,
    /// Events emitted, in order.
    pub events: Vec<AsrEvent>,
}

/// The shared script replayed by every engine a factory creates.
#[derive(Debug, Clone, Default)]
pub struct EngineScript {
    steps: Vec<ScriptStep>,
    finish_events: Vec<AsrEvent>,
    fail_at: Option<(u64, String)>,
}

/// Builder for a deterministic scripted engine / engine factory.
///
/// ```
/// use sones::asr::{AsrEvent, Word};
/// use sones::dictation::fixtures::{word, ScriptedEngine};
///
/// let factory = ScriptedEngine::builder()
///     .on_frames(1600, vec![AsrEvent::Committed(vec![word("hello", 0.0, 0.3)])])
///     .build_factory(&["en"]);
/// let mut engine = factory().unwrap();
/// let events = engine.push(&[0.0; 1600]).unwrap();
/// assert_eq!(events.len(), 1);
/// ```
#[derive(Debug, Clone, Default)]
pub struct ScriptedEngine {
    script: Arc<EngineScript>,
    languages: Vec<String>,
    hold: Option<Arc<std::sync::atomic::AtomicBool>>,
    seen: u64,
    cursor: usize,
    finished: bool,
}

impl ScriptedEngine {
    /// Start a script builder (empty script: silence in, empty out).
    pub fn builder() -> ScriptBuilder {
        ScriptBuilder {
            script: EngineScript::default(),
            hold: None,
        }
    }
}

/// Builder for [`ScriptedEngine`] (see [`ScriptedEngine::builder`]).
#[derive(Debug, Clone, Default)]
pub struct ScriptBuilder {
    script: EngineScript,
    hold: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl ScriptBuilder {
    /// Emit `events` once the engine has received `at_frames` frames.
    pub fn on_frames(mut self, at_frames: u64, events: Vec<AsrEvent>) -> Self {
        self.script.steps.push(ScriptStep { at_frames, events });
        self.script.steps.sort_by_key(|s| s.at_frames);
        self
    }

    /// Events emitted by `finish()` (the session's final flush).
    pub fn finish_with(mut self, events: Vec<AsrEvent>) -> Self {
        self.script.finish_events = events;
        self
    }

    /// Fail every `push()` once the engine has received `at_frames`
    /// frames (worker-failure fixtures).
    pub fn fail_at(mut self, at_frames: u64, reason: &str) -> Self {
        self.script.fail_at = Some((at_frames, reason.to_string()));
        self
    }

    /// Block inside `push()` until `released` becomes true (fixture-only
    /// pacing: deterministically holds the worker mid-stream so backlog,
    /// overflow and discard accounting are exact in tests).
    pub fn hold_until_released(mut self, released: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.hold = Some(released);
        self
    }

    /// A single engine replaying the script.
    pub fn build(self, languages: &[&str]) -> ScriptedEngine {
        ScriptedEngine {
            script: Arc::new(self.script),
            languages: languages.iter().map(|s| (*s).to_string()).collect(),
            hold: self.hold,
            seen: 0,
            cursor: 0,
            finished: false,
        }
    }

    /// A factory creating a fresh engine per episode, each replaying the
    /// same script (deterministic across rapid start/stop cycles).
    pub fn build_factory(self, languages: &[&str]) -> EngineFactory {
        let proto = self.build(languages);
        Arc::new(move || {
            Ok(Box::new(ScriptedEngine {
                script: Arc::clone(&proto.script),
                languages: proto.languages.clone(),
                hold: proto.hold.clone(),
                seen: 0,
                cursor: 0,
                finished: false,
            }))
        })
    }
}

impl AsrEngine for ScriptedEngine {
    fn languages(&self) -> &[String] {
        &self.languages
    }

    fn push(&mut self, samples: &[f32]) -> Result<Vec<AsrEvent>, AsrError> {
        if self.finished {
            return Err(AsrError::BadState);
        }
        while let Some(released) = &self.hold {
            if released.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // Fail at the START of a push once the threshold was passed:
        // events due in earlier pushes are never swallowed by the error.
        if let Some((at, reason)) = &self.script.fail_at {
            if self.seen >= *at {
                return Err(AsrError::Runtime(reason.clone()));
            }
        }
        self.seen += samples.len() as u64;
        let mut out = Vec::new();
        while self.cursor < self.script.steps.len()
            && self.script.steps[self.cursor].at_frames <= self.seen
        {
            out.extend(self.script.steps[self.cursor].events.clone());
            self.cursor += 1;
        }
        Ok(out)
    }

    fn finish(&mut self) -> Result<Vec<AsrEvent>, AsrError> {
        if self.finished {
            return Err(AsrError::BadState);
        }
        self.finished = true;
        if let Some((at, reason)) = &self.script.fail_at {
            if self.seen >= *at {
                return Err(AsrError::Runtime(reason.clone()));
            }
        }
        Ok(self.script.finish_events.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_emits_at_frame_thresholds_in_order() {
        let mut e = ScriptedEngine::builder()
            .on_frames(200, vec![AsrEvent::Language("en".into())])
            .on_frames(100, vec![AsrEvent::EndOfTurn { at: 1.0, p: 0.9 }])
            .build(&["en"]);
        assert!(e.push(&[0.0; 50]).unwrap().is_empty()); // 50 seen
        assert!(e.push(&[0.0; 40]).unwrap().is_empty()); // 90 seen
        let batch = e.push(&[0.0; 100]).unwrap(); // 190 seen: first step only
        assert_eq!(batch.len(), 1);
        assert!(matches!(batch[0], AsrEvent::EndOfTurn { .. }));
        let batch = e.push(&[0.0; 10]).unwrap(); // 200 seen: second step
        assert_eq!(batch.len(), 1);
        assert!(matches!(batch[0], AsrEvent::Language(_)));
    }

    #[test]
    fn finish_emits_only_finish_events_and_is_one_shot() {
        let mut e = ScriptedEngine::builder()
            .on_frames(1_000_000, vec![AsrEvent::Language("x".into())])
            .finish_with(vec![AsrEvent::Committed(vec![word("done", 0.0, 0.5)])])
            .build(&[]);
        assert!(e.push(&[0.0; 10]).unwrap().is_empty()); // threshold not reached
        let fin = e.finish().unwrap();
        assert_eq!(fin.len(), 1); // the unreached step is NOT emitted
        assert!(matches!(e.finish(), Err(AsrError::BadState)));
    }

    #[test]
    fn fail_at_triggers_engine_errors() {
        let mut e = ScriptedEngine::builder()
            .fail_at(30, "audio device gone")
            .build(&[]);
        assert!(e.push(&[0.0; 20]).unwrap().is_empty()); // 20 seen
        assert!(e.push(&[0.0; 20]).unwrap().is_empty()); // crosses 30, events kept
        assert!(matches!(
            e.push(&[0.0; 1]),
            Err(AsrError::Runtime(m)) if m == "audio device gone"
        ));
    }

    #[test]
    fn factory_replays_deterministically_per_episode() {
        let f = ScriptedEngine::builder()
            .on_frames(10, vec![AsrEvent::Language("en".into())])
            .build_factory(&["en"]);
        for _ in 0..3 {
            let mut e = f().unwrap();
            assert_eq!(e.push(&[0.0; 10]).unwrap().len(), 1);
        }
    }

    #[test]
    fn manual_clock_moves_only_on_advance() {
        let c = ManualClock::new();
        assert_eq!(c.now_ms(), 0);
        c.advance(500);
        assert_eq!(c.now_ms(), 500);
        c.set(42);
        assert_eq!(c.now_ms(), 42);
    }
}
