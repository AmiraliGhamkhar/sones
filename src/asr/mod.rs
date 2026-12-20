//! ASR engine boundary.
//!
//! The engine contract mirrors TinyASR's streaming model: push mono f32
//! samples at 16 kHz, receive a batch of [`AsrEvent`]s; `finish` flushes and
//! freezes everything. [`NullEngine`] implements the same contract without
//! recognition so session/app logic can run (and be tested) without models.

/// Decoder-level biasing toward the medical lexicon (v0.3.0).
pub mod bias;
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
    /// Language assumed first when several are allowed (empty = the
    /// first requested one).
    pub start_lang: String,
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
    /// Expected decode real-time factor (TinyASR `Options::decode_rtf`);
    /// only used by TinyASR when no clock is passed, and Sones always
    /// passes one.
    pub decode_rtf: f32,
    /// Decoder biasing toward the medical lexicon (`[asr.biasing]`).
    pub biasing: crate::config::BiasingConfig,
}

impl EngineConfig {
    /// Engine settings for the dictation application.
    ///
    /// In live injection mode (`injection.mode = "live"`, the default) the
    /// tinypar paragraph model is left out unless `asr.para_live` is set:
    /// live delivery is append-only and drops paragraph breaks, so loading
    /// and running it only costs CPU at Stop and a `Replaced` rewrite.
    pub fn from_config(config: &Config) -> EngineConfig {
        let mut cfg = Self::for_file(config);
        if config.injection.live() && !config.asr.para_live {
            cfg.para = std::path::PathBuf::new();
        }
        cfg
    }

    /// Engine settings for file transcription (`--transcribe`): the
    /// paragraph model is loaded whenever `asr.para` names a file, since
    /// the whole transcript is printed at once and keeps its breaks.
    pub fn for_file(config: &Config) -> EngineConfig {
        EngineConfig {
            language: config.app.language.clone(),
            start_lang: config.asr.start_lang.clone(),
            beam: config.asr.effective_beam(),
            threads: config.asr.effective_threads(),
            model: config.asr.model.clone(),
            vad: config.asr.vad.clone(),
            para: config.asr.para.clone(),
            low_cpu: config.asr.effective_low_cpu(),
            decode_rtf: config.asr.decode_rtf,
            biasing: config.asr.biasing.clone(),
        }
    }

    /// True when the paragraph model is configured for this session.
    pub fn para_enabled(&self) -> bool {
        !self.para.as_os_str().is_empty()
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

/// Number of physical CPU cores (used by the `quality` profile).
///
/// Windows: counts `RelationProcessorCore` records from
/// `GetLogicalProcessorInformationEx`. Elsewhere, or if that call fails:
/// the logical CPU count from the standard library. Always at least 1.
pub fn physical_cores() -> usize {
    static CORES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CORES.get_or_init(|| {
        #[cfg(windows)]
        if let Some(cores) = windows_physical_cores() {
            return cores.max(1);
        }
        std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1)
    })
}

#[cfg(windows)]
fn windows_physical_cores() -> Option<usize> {
    // SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX records start with
    // { Relationship: u32, Size: u32 }; only the header is read.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalProcessorInformationEx(
            relationship: i32,
            buffer: *mut u8,
            returned_length: *mut u32,
        ) -> i32;
    }
    const RELATION_PROCESSOR_CORE: i32 = 0;
    let mut len = 0u32;
    // SAFETY: a null buffer with length 0 only queries the needed size.
    unsafe {
        GetLogicalProcessorInformationEx(RELATION_PROCESSOR_CORE, std::ptr::null_mut(), &mut len)
    };
    if len == 0 || len > 1 << 20 {
        return None;
    }
    // u64 storage keeps the records 8-byte aligned.
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: `buf` holds at least `len` writable bytes.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RELATION_PROCESSOR_CORE,
            buf.as_mut_ptr().cast::<u8>(),
            &mut len,
        )
    };
    if ok == 0 {
        return None;
    }
    let bytes = (len as usize).min(buf.len() * 8);
    // SAFETY: reinterpreting initialized u64 storage as bytes.
    let raw = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), bytes) };
    let mut offset = 0usize;
    let mut cores = 0usize;
    while offset + 8 <= raw.len() {
        let relationship = u32::from_ne_bytes(raw[offset..offset + 4].try_into().ok()?);
        let size = u32::from_ne_bytes(raw[offset + 4..offset + 8].try_into().ok()?) as usize;
        if size == 0 {
            break;
        }
        if relationship == RELATION_PROCESSOR_CORE as u32 {
            cores += 1;
        }
        offset += size;
    }
    (cores > 0).then_some(cores)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tinypar_is_off_in_live_mode_and_on_for_files() {
        let live = Config::default();
        assert!(live.injection.live());
        assert!(!EngineConfig::from_config(&live).para_enabled());
        assert!(EngineConfig::for_file(&live).para_enabled());

        let on_stop = Config::from_toml_str("[injection]\nmode = \"on_stop\"\n").unwrap();
        assert!(EngineConfig::from_config(&on_stop).para_enabled());

        let opted_in = Config::from_toml_str("[asr]\npara_live = true\n").unwrap();
        assert!(EngineConfig::from_config(&opted_in).para_enabled());

        let disabled = Config::from_toml_str("[asr]\npara = \"\"\n").unwrap();
        assert!(!EngineConfig::for_file(&disabled).para_enabled());
    }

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
