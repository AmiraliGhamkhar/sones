//! TinyASR engine adapter (the only ASR engine of the product).
//!
//! Wraps the vendored `tinyasr` crate ([1]) behind [`AsrEngine`]:
//!
//! * [`AsrModels`] loads and validates the model assets **once** per
//!   process ([`crate::asr::model_assets`]); the loaded models are kept in
//!   memory for as long as the application runs,
//! * [`TinyEngine`] opens one streaming `tinyasr::Session` per dictation
//!   session on top of them and adapts every documented event
//!   (Partial / Commit / Replace / Language / Eou).
//!
//! The engine consumes mono `f32` samples at 16 kHz and is not `Send` on
//! purpose: TinyASR sessions carry a non-`Send` clock closure and are
//! driven from the session thread only.
//!
//! [1]: https://github.com/dkaraush/tinyasr (GPL-3.0-or-later, see
//! [`crate::license`]).
//!
//! Lifetime note: `tinyasr::Session` borrows its `Models`, so the models
//! are leaked (`Box::leak`) to obtain a `'static` borrow. The leaked memory
//! (tens of MB) lives for the process lifetime by design — the models are
//! loaded once and reused for every session — and is reclaimed at process
//! exit.

use tinyasr::{Event, Models, Options, Session};

use super::model_assets::{
    ModelCapabilities, ModelKind, detect_capabilities, engine_rejection, read_model_file,
};
use super::{AsrEngine, AsrEvent, EngineConfig, Word};
use crate::error::AsrError;

/// The loaded ASR/VAD models, shared by all dictation sessions.
///
/// Loaded once per process ([`AsrModels::load`]) and kept in memory while
/// the application runs; cheap to clone (the heavy state is shared).
#[derive(Clone)]
pub struct AsrModels {
    inner: &'static Models,
    languages: Vec<String>,
    capabilities: ModelCapabilities,
    bias_phrases: usize,
}

/// The lexicon bias for `cfg`, or `None` when biasing is off or cannot act
/// (greedy decoding). A configured lexicon file that is missing or invalid is
/// an error (a silently ignored safety-relevant file would be worse).
fn load_bias(cfg: &EngineConfig) -> Result<Option<super::bias::LexiconBias>, AsrError> {
    if !cfg.biasing.enabled {
        tracing::info!("lexicon biasing disabled (asr.biasing.enabled = false)");
        return Ok(None);
    }
    if cfg.beam < 2 {
        tracing::info!("lexicon biasing inactive: greedy decoding (beam 1)");
        return Ok(None);
    }
    let lexicon = if cfg.biasing.lexicon.as_os_str().is_empty() {
        crate::processing::lexicon::Lexicon::builtin()
    } else {
        crate::processing::lexicon::Lexicon::from_path(&cfg.biasing.lexicon)
    }
    .map_err(|e| AsrError::ModelInvalid {
        path: cfg.biasing.lexicon.clone(),
        reason: e.to_string(),
    })?;
    let bias = super::bias::LexiconBias::new(&lexicon, cfg.biasing.params());
    tracing::info!(
        phrases = bias.phrase_count(),
        version = %lexicon.version,
        "lexicon biasing enabled"
    );
    Ok(Some(bias))
}

impl std::fmt::Debug for AsrModels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsrModels")
            .field("languages", &self.languages)
            .finish_non_exhaustive()
    }
}

impl AsrModels {
    /// Read, validate and load the model assets configured in `cfg`.
    ///
    /// Files are local application assets; nothing is downloaded here.
    /// Missing, empty, compressed, wrong-type or corrupt files are
    /// rejected with [`AsrError::ModelIo`] / [`AsrError::ModelInvalid`].
    pub fn load(cfg: &EngineConfig) -> Result<AsrModels, AsrError> {
        let asr = read_model_file(&cfg.model, ModelKind::Recognizer)?;
        let vad = read_model_file(&cfg.vad, ModelKind::Vad)?;
        let mut models = Models::load(tinyasr::Files {
            asr: &asr,
            vad: &vad,
        })
        .map_err(|reason| engine_rejection(&cfg.model, reason))?;
        if cfg.para.as_os_str().is_empty() {
            tracing::info!("tinypar paragraph model disabled (asr.para is empty)");
        } else if !cfg.para.exists() {
            // Optional asset: a bundle without it still dictates; say so
            // loudly instead of failing start-up.
            tracing::warn!(
                path = %cfg.para.display(),
                "tinypar paragraph model not found; paragraph breaks disabled"
            );
        } else {
            let para = read_model_file(&cfg.para, ModelKind::Paragraph)?;
            models
                .set_para(Some(&para))
                .map_err(|reason| engine_rejection(&cfg.para, reason))?;
            tracing::info!(path = %cfg.para.display(), "tinypar paragraph model loaded");
        }
        // v0.3.0: decoder biasing toward the medical lexicon (beam >= 2).
        let bias = load_bias(cfg)?;
        let biasing = bias.as_ref().map(|b| b.phrase_count()).unwrap_or(0);
        if let Some(b) = bias {
            models.set_bias(Some(std::sync::Arc::new(b)));
        }
        // Worker threads for the engine (requirement: configurable thread
        // count); 1 = calling thread only, the tinyasr default.
        models.set_threads(cfg.threads.max(1));
        let languages: Vec<String> = models.langs().iter().map(|s| (*s).to_string()).collect();
        let capabilities = detect_capabilities(&asr);
        Ok(AsrModels {
            // Leaked so every session can borrow it as 'static (module docs).
            inner: Box::leak(Box::new(models)),
            languages,
            capabilities,
            bias_phrases: biasing,
        })
    }

    /// Number of lexicon phrases the decoder is biased toward (0 = biasing
    /// off).
    pub fn bias_phrases(&self) -> usize {
        self.bias_phrases
    }

    /// Verified capabilities of the loaded recognizer (detected from the
    /// model file's own tensor names).
    pub fn capabilities(&self) -> ModelCapabilities {
        self.capabilities
    }

    /// Language codes **inside the model file** (its own codes — the file
    /// name such as `en-fa` is not evidence of anything).
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// Streaming chunk size of the recognizer, milliseconds.
    pub fn chunk_ms(&self) -> u32 {
        self.inner.chunk_ms()
    }

    /// Open one streaming dictation session on top of these models.
    ///
    /// `cfg.language` selects the recognition languages: a single code
    /// ("fa"), several codes ("fa,en"), or "auto"/"" for every language the
    /// model provides. Codes are verified against [`AsrModels::languages`].
    pub fn new_session(&self, cfg: &EngineConfig) -> Result<TinyEngine, AsrError> {
        let requested = parse_languages(&cfg.language);
        let mut langs: Vec<String> = Vec::new();
        for code in &requested {
            match self.languages.iter().find(|l| l.eq_ignore_ascii_case(code)) {
                Some(l) => langs.push(l.clone()),
                None => {
                    return Err(AsrError::UnsupportedLanguage {
                        requested: code.clone(),
                        available: self.languages.join(", "),
                    });
                }
            }
        }
        if langs.is_empty() {
            langs = self.languages.clone();
        }
        let opts = Options {
            start_lang: start_language(&cfg.start_lang, &requested, &langs),
            // A real monotonic clock: TinyASR spaces re-decodes by how long
            // they actually took instead of estimating `decode_rtf` x audio.
            clock: Some(monotonic_clock()),
            beam: cfg.beam.max(1),
            low_cpu: cfg.low_cpu,
            decode_rtf: cfg.decode_rtf,
        };
        let refs: Vec<&str> = langs.iter().map(String::as_str).collect();
        let session = Session::new(self.inner, &refs, opts);
        Ok(TinyEngine {
            session,
            languages: self.languages.clone(),
            finished: false,
        })
    }
}

/// Seconds since the session was opened, from a monotonic clock.
fn monotonic_clock() -> Box<dyn Fn() -> f64> {
    let origin = std::time::Instant::now();
    Box::new(move || origin.elapsed().as_secs_f64())
}

/// The language TinyASR assumes first: `configured` when it is one of the
/// allowed languages, else the first requested code, else the first
/// allowed one (TinyASR's own rule for an empty value).
fn start_language(configured: &str, requested: &[String], allowed: &[String]) -> String {
    if let Some(code) = allowed
        .iter()
        .find(|l| !configured.is_empty() && l.eq_ignore_ascii_case(configured))
    {
        return code.clone();
    }
    requested.first().cloned().unwrap_or_default()
}

/// "fa" | "en" | "fa,en" | "auto" | "" → requested codes (empty = all).
fn parse_languages(spec: &str) -> Vec<String> {
    let spec = spec.trim();
    if spec.is_empty() || spec.eq_ignore_ascii_case("auto") {
        return Vec::new();
    }
    spec.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// One streaming dictation session backed by TinyASR.
pub struct TinyEngine {
    session: Session<'static>,
    languages: Vec<String>,
    finished: bool,
}

impl std::fmt::Debug for TinyEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TinyEngine")
            .field("languages", &self.languages)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl AsrEngine for TinyEngine {
    fn languages(&self) -> &[String] {
        &self.languages
    }

    fn push(&mut self, samples: &[f32]) -> Result<Vec<AsrEvent>, AsrError> {
        if self.finished {
            return Err(AsrError::BadState);
        }
        Ok(self
            .session
            .push(samples)
            .into_iter()
            .map(convert)
            .collect())
    }

    fn finish(&mut self) -> Result<Vec<AsrEvent>, AsrError> {
        if self.finished {
            return Err(AsrError::BadState);
        }
        self.finished = true;
        Ok(self.session.finish().into_iter().map(convert).collect())
    }
}

fn convert(event: Event) -> AsrEvent {
    match event {
        Event::Commit(words) => AsrEvent::Committed(words.into_iter().map(word).collect()),
        Event::Replace(words) => AsrEvent::Replaced(words.into_iter().map(word).collect()),
        Event::Partial { open, tail } => AsrEvent::Partial {
            open: open.into_iter().map(word).collect(),
            tail: tail.into_iter().map(word).collect(),
        },
        Event::Language(code) => AsrEvent::Language(code),
        Event::Eou { at, p } => AsrEvent::EndOfTurn { at, p },
    }
}

fn word(w: tinyasr::Word) -> Word {
    Word {
        text: w.text,
        start: w.start,
        end: w.end,
        join: w.join,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn cfg() -> EngineConfig {
        EngineConfig {
            language: "fa".into(),
            start_lang: "fa".into(),
            beam: 4,
            threads: 1,
            model: Path::new("/nonexistent/en-fa.tzf").to_path_buf(),
            vad: Path::new("/nonexistent/silero_vad.onnx").to_path_buf(),
            para: std::path::PathBuf::new(),
            low_cpu: false,
            decode_rtf: 0.1,
            biasing: crate::config::BiasingConfig::default(),
        }
    }

    #[test]
    fn missing_model_files_report_the_path() {
        let err = AsrModels::load(&cfg()).unwrap_err();
        match err {
            AsrError::ModelIo { path, .. } => {
                assert!(path.to_string_lossy().contains("en-fa.tzf"))
            }
            other => panic!("expected ModelIo, got {other:?}"),
        }
    }

    #[test]
    fn start_language_prefers_an_allowed_configured_code() {
        let allowed = vec!["en".to_string(), "fa".to_string()];
        assert_eq!(start_language("fa", &[], &allowed), "fa");
        assert_eq!(start_language("FA", &[], &allowed), "fa");
        // Not allowed: fall back to the first requested code.
        let only_en = vec!["en".to_string()];
        assert_eq!(start_language("fa", &only_en, &only_en), "en");
        assert_eq!(start_language("", &[], &allowed), "");
    }

    #[test]
    fn the_clock_is_monotonic_and_starts_near_zero() {
        let clock = monotonic_clock();
        let a = clock();
        let b = clock();
        assert!((0.0..1.0).contains(&a), "{a}");
        assert!(b >= a);
    }

    #[test]
    fn language_specs_parse() {
        assert_eq!(parse_languages("fa"), vec!["fa".to_string()]);
        assert_eq!(parse_languages("fa,en"), vec!["fa", "en"]);
        assert_eq!(parse_languages(" fa , en "), vec!["fa", "en"]);
        assert!(parse_languages("auto").is_empty());
        assert!(parse_languages("").is_empty());
        assert!(parse_languages("AUTO").is_empty());
    }
}
