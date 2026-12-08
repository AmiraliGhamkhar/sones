//! ASR engine boundary.
//!
//! The engine contract mirrors TinyASR's streaming model: push mono f32
//! samples at 16 kHz, receive a batch of [`AsrEvent`]s; `finish` flushes and
//! freezes everything. [`NullEngine`] implements the same contract without
//! recognition so session/app logic can run (and be tested) without models.

pub mod model_assets;
pub mod tiny;
pub mod transcript;

pub use transcript::Transcript;

use crate::config::Config;
use crate::error::AsrError;

/// A recognized word with punctuation and word-level timings.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    /// Word text, including punctuation/capitalization from the engine.
    pub text: String,
    /// Start time in seconds from the start of the audio.
    pub start: f32,
    /// End time in seconds from the start of the audio.
    pub end: f32,
    /// True when the unit continues the previous word without a space
    /// (character/syllable units in some scripts).
    pub join: bool,
}

/// What the engine reports, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum AsrEvent {
    /// Final words; they never change.
    Committed(Vec<Word>),
    /// Whole-session rewrite at `finish` (when a paragraph model is loaded).
    Replaced(Vec<Word>),
    /// Not-final words, replacing the previous partial: `open` from the
    /// full-context re-decode, `tail` from the streaming pass.
    Partial {
        /// Full-context words of the open sentence.
        open: Vec<Word>,
        /// Streaming-pass words after them (newest, least sure).
        tail: Vec<Word>,
    },
    /// The recognizer switched language (its code).
    Language(String),
    /// End-of-turn diagnostics: pause at `at` seconds with P(finished) `p`.
    EndOfTurn {
        /// Time of the pause, seconds.
        at: f32,
        /// Probability the speaker has finished.
        p: f32,
    },
}

/// Settings for constructing an engine session.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Language slot to recognize in: one code ("fa"), several ("fa,en"),
    /// or "auto"/"" for every language the model provides.
    pub language: String,
    /// Beam width of the full-context pass (1 = greedy).
    pub beam: usize,
    /// Worker threads (1 = calling thread only).
    pub threads: usize,
    /// Uncompressed TinyASR model (`.tzf`).
    pub model: std::path::PathBuf,
    /// Silero VAD ONNX file (v5 or v6).
    pub vad: std::path::PathBuf,
    /// Optional tinypar model (`.tpar`); empty path disables it.
    pub para: std::path::PathBuf,
    /// Save CPU in live sessions (TinyASR `Options::low_cpu`).
    pub low_cpu: bool,
    /// Expected decode real-time factor used to pace re-decodes
    /// (TinyASR `Options::decode_rtf`).
    pub decode_rtf: f32,
}

impl EngineConfig {
    /// Engine settings from the application configuration.
    pub fn from_config(config: &Config) -> EngineConfig {
        EngineConfig {
            language: config.app.language.clone(),
            beam: config.asr.beam,
            threads: config.asr.threads,
            model: config.asr.model.clone(),
            vad: config.asr.vad.clone(),
            para: config.asr.para.clone(),
            low_cpu: config.asr.low_cpu,
            decode_rtf: config.asr.decode_rtf,
        }
    }
}

/// Streaming speech-recognition engine.
///
/// Not `Send` on purpose: TinyASR sessions carry a non-`Send` clock closure
/// and the engine is meant to be driven from a single session thread (Phase 2
/// creates and uses it there), so moving between threads is not part of the
/// contract.
pub trait AsrEngine {
    /// Languages the loaded model provides (its own codes).
    fn languages(&self) -> &[String];
    /// Feed samples (mono f32 at 16 kHz); returns events in order.
    fn push(&mut self, samples: &[f32]) -> Result<Vec<AsrEvent>, AsrError>;
    /// Flush and freeze; returns the remaining events. The engine must not
    /// be pushed to afterwards.
    fn finish(&mut self) -> Result<Vec<AsrEvent>, AsrError>;
}

/// Engine that performs no recognition. Deterministic: `push` yields no
/// events, `finish` yields one empty `Committed`.
#[derive(Debug)]
pub struct NullEngine {
    languages: Vec<String>,
    finished: bool,
}

impl NullEngine {
    /// Create a null engine claiming the given language slots.
    pub fn new(language: &str) -> Self {
        Self {
            languages: vec![language.to_string()],
            finished: false,
        }
    }
}

impl AsrEngine for NullEngine {
    fn languages(&self) -> &[String] {
        &self.languages
    }

    fn push(&mut self, _samples: &[f32]) -> Result<Vec<AsrEvent>, AsrError> {
        if self.finished {
            return Err(AsrError::BadState);
        }
        Ok(Vec::new())
    }

    fn finish(&mut self) -> Result<Vec<AsrEvent>, AsrError> {
        if self.finished {
            return Err(AsrError::BadState);
        }
        self.finished = true;
        Ok(vec![AsrEvent::Committed(Vec::new())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_engine_is_deterministic() {
        let mut e = NullEngine::new("fa");
        assert_eq!(e.languages(), ["fa"]);
        assert_eq!(e.push(&[0.0; 160]).unwrap(), Vec::<AsrEvent>::new());
        assert_eq!(
            e.finish().unwrap(),
            vec![AsrEvent::Committed(Vec::<Word>::new())]
        );
        assert!(matches!(e.push(&[]), Err(AsrError::BadState)));
        assert!(matches!(e.finish(), Err(AsrError::BadState)));
    }
}
