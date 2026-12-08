//! TinyASR engine adapter.
//!
//! Wraps the vendored `tinyasr` crate ([1]) behind [`AsrEngine`]. Models are
//! loaded from uncompressed bytes (`.tzf` + `silero_vad.onnx`, optionally a
//! `.tpar` paragraph model); the library does not decompress `.gz` — model
//! files are unpacked at deployment time.
//!
//! [1]: https://github.com/dkaraush/tinyasr (GPL-3.0-or-later, see
//! [`crate::license`])
//!
//! Lifetime note: `tinyasr::Session` borrows its `Models`, so the models are
//! leaked (`Box::leak`) to obtain a `'static` borrow. One engine lives for
//! the process lifetime; the leaked memory (tens of MB per loaded model) is
//! reclaimed at process exit.

use std::path::Path;

use tinyasr::{Event, Models, Options, Session};

use super::{AsrEngine, AsrEvent, EngineConfig, Word};
use crate::error::AsrError;

/// Streaming recognition backed by TinyASR.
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

impl TinyEngine {
    /// Load model files and open a streaming session for `language`.
    pub fn load(cfg: &EngineConfig) -> Result<TinyEngine, AsrError> {
        let asr = read_model(&cfg.model)?;
        let vad = read_model(&cfg.vad)?;
        let mut models = Models::load(tinyasr::Files {
            asr: &asr,
            vad: &vad,
        })
        .map_err(|reason| AsrError::ModelInvalid {
            path: cfg.model.clone(),
            reason: reason.into(),
        })?;
        if !cfg.para.as_os_str().is_empty() {
            let para = read_model(&cfg.para)?;
            models
                .set_para(Some(&para))
                .map_err(|reason| AsrError::ModelInvalid {
                    path: cfg.para.clone(),
                    reason: reason.into(),
                })?;
        }
        models.set_threads(cfg.threads.max(1));

        let available: Vec<String> = models.langs().into_iter().map(str::to_string).collect();
        if !available
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&cfg.language))
        {
            return Err(AsrError::UnsupportedLanguage(cfg.language.clone()));
        }

        // Leaked so the session can borrow it as 'static (see module docs).
        let models: &'static Models = Box::leak(Box::new(models));
        let opts = Options {
            start_lang: cfg.language.clone(),
            beam: cfg.beam.max(1),
            ..Options::default()
        };
        let langs = [cfg.language.as_str()];
        let session = Session::new(models, &langs, opts);
        Ok(TinyEngine {
            session,
            languages: available,
            finished: false,
        })
    }
}

fn read_model(path: &Path) -> Result<Vec<u8>, AsrError> {
    std::fs::read(path).map_err(|source| AsrError::ModelIo {
        path: path.to_path_buf(),
        source,
    })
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

    #[test]
    fn missing_model_files_report_the_path() {
        let cfg = EngineConfig {
            language: "fa".into(),
            beam: 4,
            threads: 1,
            model: Path::new("/nonexistent/en-fa.tzf").to_path_buf(),
            vad: Path::new("/nonexistent/silero_vad.onnx").to_path_buf(),
            para: PathBuf::new(),
        };
        let err = TinyEngine::load(&cfg).unwrap_err();
        match err {
            AsrError::ModelIo { path, .. } => {
                assert!(path.to_string_lossy().contains("en-fa.tzf"))
            }
            other => panic!("expected ModelIo, got {other:?}"),
        }
    }

    use std::path::PathBuf;
}
