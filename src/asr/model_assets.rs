//! Validation of local ASR model assets.
//!
//! Model files are runtime assets supplied next to the application
//! (see `models/`); they are **never downloaded at run time**. Before a
//! file reaches the engine it is checked so that missing, corrupted or
//! incompatible assets fail with a precise error instead of a deep engine
//! failure:
//!
//! * missing/unreadable → [`AsrError::ModelIo`],
//! * empty, still `.gz`-compressed, or wrong file type →
//!   [`AsrError::ModelInvalid`] with the reason,
//! * structurally broken but plausibly typed files → rejected by the engine
//!   load itself, mapped to [`AsrError::ModelInvalid`].

use std::path::{Path, PathBuf};

use crate::error::AsrError;

/// Which kind of model asset a file is, for type-specific checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    /// TinyASR recognizer (`.tzf`, magic `TZF1`..=`TZF7`).
    Recognizer,
    /// Silero VAD ONNX graph (`silero_vad.onnx`, v5 or v6).
    Vad,
    /// tinypar paragraph model (`.tpar`, magic `TPAR`).
    Paragraph,
}

impl ModelKind {
    fn label(self) -> &'static str {
        match self {
            ModelKind::Recognizer => "recognizer",
            ModelKind::Vad => "VAD",
            ModelKind::Paragraph => "paragraph",
        }
    }
}

/// Smallest plausible uncompressed `.tzf` size (real models are tens of MB).
const MIN_RECOGNIZER_BYTES: usize = 1024 * 1024;

/// Read a model file from local assets and validate it.
pub fn read_model_file(path: &Path, kind: ModelKind) -> Result<Vec<u8>, AsrError> {
    let bytes = std::fs::read(path).map_err(|source| AsrError::ModelIo {
        path: path.to_path_buf(),
        source,
    })?;
    validate_model_bytes(path, kind, &bytes)?;
    Ok(bytes)
}

/// Validate model bytes already in memory.
pub fn validate_model_bytes(path: &Path, kind: ModelKind, bytes: &[u8]) -> Result<(), AsrError> {
    let invalid = |reason: String| AsrError::ModelInvalid {
        path: path.to_path_buf(),
        reason,
    };
    if bytes.is_empty() {
        return Err(invalid("file is empty (corrupted download?)".into()));
    }
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(invalid(format!(
            "still gzip-compressed; TinyASR loads the uncompressed {} file (unpack the .gz first)",
            kind.label()
        )));
    }
    match kind {
        ModelKind::Recognizer => {
            if bytes.len() < MIN_RECOGNIZER_BYTES {
                return Err(invalid(format!(
                    "suspiciously small ({} bytes); a recognizer model is tens of MB (corrupted or truncated?)",
                    bytes.len()
                )));
            }
            let magic = &bytes[..4];
            let known = (b'1'..=b'7').contains(&magic[3]) && &magic[..3] == b"TZF";
            if !known {
                return Err(invalid(format!(
                    "incompatible model: magic {:?} is not a TinyASR recognizer (expected TZF1..TZF7)",
                    String::from_utf8_lossy(magic)
                )));
            }
        }
        ModelKind::Paragraph => {
            if !bytes.starts_with(b"TPAR") {
                return Err(invalid(format!(
                    "incompatible model: magic {:?} is not a tinypar paragraph model (expected TPAR*)",
                    String::from_utf8_lossy(&bytes[..4.min(bytes.len())])
                )));
            }
        }
        ModelKind::Vad => {
            // ONNX graphs are protobuf without a file magic; sanity-check
            // that the graph really is a Silero VAD. The engine's own
            // parser rejects anything deeper than this.
            let looks_onnx =
                bytes.windows(4).any(|w| w == b"onnx") || bytes.windows(6).any(|w| w == b"silero");
            if !looks_onnx {
                return Err(invalid(
                    "incompatible model: does not look like a Silero VAD ONNX graph".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Map an engine rejection onto [`AsrError::ModelInvalid`].
pub(crate) fn engine_rejection(path: &Path, reason: &str) -> AsrError {
    AsrError::ModelInvalid {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    }
}

/// The configured model paths, as a plain record (diagnostics).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPaths {
    /// Recognizer (`.tzf`).
    pub recognizer: PathBuf,
    /// Silero VAD (`.onnx`).
    pub vad: PathBuf,
    /// Optional paragraph model (`.tpar`).
    pub paragraph: Option<PathBuf>,
}

/// Verified capabilities of a recognizer model file.
///
/// tinyasr does not expose these, so they are detected from the model's
/// own tensor names (the parser looks up exactly these prefixes, e.g.
/// `eou_head.e.0.weight`): the capability flags are honest observations
/// of the asset, not assumptions from its file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCapabilities {
    /// The model has an end-of-turn head (`eou_head.*` tensors, v5.6+):
    /// TinyASR emits [`crate::asr::AsrEvent::EndOfTurn`] signals and can
    /// end sentences at speaker-finish probabilities. Without it, a
    /// sentence ends only after the library's internal silence gap.
    pub eou_head: bool,
}

/// Detect capabilities from recognizer model bytes (already validated).
pub fn detect_capabilities(recognizer_bytes: &[u8]) -> ModelCapabilities {
    ModelCapabilities {
        eou_head: recognizer_bytes.windows(8).any(|w| w == b"eou_head"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sones-assets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn missing_file_reports_the_path() {
        let err = read_model_file(Path::new("/nonexistent/en-fa.tzf"), ModelKind::Recognizer)
            .unwrap_err();
        match err {
            AsrError::ModelIo { path, .. } => {
                assert!(path.to_string_lossy().contains("en-fa.tzf"))
            }
            other => panic!("expected ModelIo, got {other:?}"),
        }
    }

    #[test]
    fn empty_file_is_invalid() {
        let p = tmp("empty.tzf", b"");
        let err = validate_model_bytes(&p, ModelKind::Recognizer, b"").unwrap_err();
        assert!(matches!(err, AsrError::ModelInvalid { .. }));
        assert!(err.to_string().contains("empty"));
    }

    #[test]
    fn gzip_compressed_asset_is_rejected_with_unpack_hint() {
        let gz = [0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00];
        let p = tmp("en-fa.tzf.gz", &gz);
        let err = validate_model_bytes(&p, ModelKind::Recognizer, &gz).unwrap_err();
        assert!(err.to_string().contains("gzip"), "{err}");
        assert!(err.to_string().contains("uncompressed"), "{err}");
    }

    #[test]
    fn wrong_magic_is_incompatible() {
        let mut bytes = b"TZF0".to_vec();
        bytes.resize(MIN_RECOGNIZER_BYTES, 0);
        let p = tmp("wrong.tzf", &bytes);
        let err = validate_model_bytes(&p, ModelKind::Recognizer, &bytes).unwrap_err();
        assert!(err.to_string().contains("incompatible"), "{err}");

        let mut not_tzf = b"ONNX".to_vec();
        not_tzf.resize(MIN_RECOGNIZER_BYTES, 0);
        let err = validate_model_bytes(&p, ModelKind::Recognizer, &not_tzf).unwrap_err();
        assert!(err.to_string().contains("TZF"), "{err}");
    }

    #[test]
    fn tiny_recognizer_is_rejected_as_truncated() {
        let bytes = b"TZF3plus a little more";
        let p = tmp("tiny.tzf", bytes);
        let err = validate_model_bytes(&p, ModelKind::Recognizer, bytes).unwrap_err();
        assert!(err.to_string().contains("small"), "{err}");
    }

    #[test]
    fn paragraph_and_vad_checks() {
        let p = tmp("x", b"x");
        let err = validate_model_bytes(&p, ModelKind::Paragraph, b"NOPE1234").unwrap_err();
        assert!(err.to_string().contains("TPAR"), "{err}");
        assert!(validate_model_bytes(&p, ModelKind::Paragraph, b"TPAR4\0\0\0xxxx").is_ok());

        let err = validate_model_bytes(&p, ModelKind::Vad, b"xxxxxxxx").unwrap_err();
        assert!(err.to_string().contains("ONNX"), "{err}");
        let mut fake = b"head".to_vec();
        fake.extend_from_slice(b"...onnx...silero...");
        assert!(validate_model_bytes(&p, ModelKind::Vad, &fake).is_ok());
    }

    #[test]
    fn engine_rejects_truncated_but_plausibly_typed_files() {
        // Passes our pre-check (magic + size), fails inside the engine:
        // this is the "corrupted" path.
        let mut bytes = b"TZF3".to_vec();
        bytes.resize(MIN_RECOGNIZER_BYTES + 16, 0x2a);
        let p = tmp("corrupt.tzf", &bytes);
        assert!(validate_model_bytes(&p, ModelKind::Recognizer, &bytes).is_ok());
        let err = tinyasr::Models::load(tinyasr::Files {
            asr: &bytes,
            vad: b"not an onnx at all",
        })
        .map_err(|reason| engine_rejection(&p, reason))
        .map(|_| ())
        .unwrap_err();
        assert!(matches!(err, AsrError::ModelInvalid { .. }), "{err:?}");
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn eou_head_marker_is_detected_from_tensor_names() {
        let mut with = b"header".to_vec();
        with.extend_from_slice(b"eou_head.e.0.weight");
        assert!(detect_capabilities(&with).eou_head);
        let without = b"header lang.0.weight decoder.other";
        assert!(!detect_capabilities(without).eou_head);
    }
}
