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
        if !cfg.para.as_os_str().is_empty() {
            let para = read_model_file(&cfg.para, ModelKind::Paragraph)?;
            models
                .set_para(Some(&para))
                .map_err(|reason| engine_rejection(&cfg.para, reason))?;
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
        })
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
            start_lang: requested.first().cloned().unwrap_or_default(),
            beam: cfg.beam.max(1),
            low_cpu: cfg.low_cpu,
            decode_rtf: cfg.decode_rtf,
            ..Options::default()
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
            beam: 4,
            threads: 1,
            model: Path::new("/nonexistent/en-fa.tzf").to_path_buf(),
            vad: Path::new("/nonexistent/silero_vad.onnx").to_path_buf(),
            para: std::path::PathBuf::new(),
            low_cpu: false,
            decode_rtf: 0.1,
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
    fn language_specs_parse() {
        assert_eq!(parse_languages("fa"), vec!["fa".to_string()]);
        assert_eq!(parse_languages("fa,en"), vec!["fa", "en"]);
        assert_eq!(parse_languages(" fa , en "), vec!["fa", "en"]);
        assert!(parse_languages("auto").is_empty());
        assert!(parse_languages("").is_empty());
        assert!(parse_languages("AUTO").is_empty());
    }
}
