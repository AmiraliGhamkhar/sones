//! Centralized error types.
//!
//! Every fallible subsystem maps its failures into one of the typed variants
//! below and the whole crate propagates [`Result`]. Display strings are
//! operator-facing: they name the failing stage and what to check next.

use std::path::PathBuf;

/// Crate-wide result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Top-level error type for the application.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Configuration file missing, unparsable or invalid.
    #[error("configuration error: {0}")]
    Config(#[from] ConfigError),
    /// Audio capture/device failure.
    #[error("audio error: {0}")]
    Audio(#[from] AudioError),
    /// Speech-recognition engine failure.
    #[error("ASR error: {0}")]
    Asr(#[from] AsrError),
    /// Dictation session lifecycle failure.
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    /// Deterministic text-processing pipeline failure (rule load).
    #[error("text processing error: {0}")]
    Processing(#[from] crate::processing::PipelineError),
    /// File system or OS I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Platform integration failure (Win32 / signal handling).
    #[error("platform error: {0}")]
    Platform(String),
}

/// Configuration loading/validation failures.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file could not be read.
    #[error("cannot read config file {path}: {source}")]
    Read {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The file is not valid TOML or does not match the schema.
    #[error("cannot parse config file {path}: {source}")]
    Parse {
        /// Path that failed.
        path: PathBuf,
        /// Underlying parse error.
        #[source]
        source: toml::de::Error,
    },
    /// A value is outside its documented range.
    #[error("invalid config value for `{field}`: {reason}")]
    Invalid {
        /// Offending field name (dotted path, e.g. `asr.beam`).
        field: String,
        /// Why the value was rejected.
        reason: String,
    },
}

/// Audio capture failures.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// No capture device matched the requested name.
    #[error("audio device not found: {0}")]
    DeviceNotFound(String),
    /// Device enumeration failed (host unavailable, permissions, ...).
    #[error("cannot enumerate audio devices: {0}")]
    Enumerate(String),
    /// The device was found but could not be started.
    #[error("failed to start capture on `{device}`: {reason}")]
    StartFailed {
        /// Device name.
        device: String,
        /// Why startup failed.
        reason: String,
    },
    /// The device cannot produce a usable sample format.
    #[error("unsupported audio format: {0}")]
    UnsupportedFormat(String),
    /// A parameter (rates, channels, capacities) is invalid.
    #[error("invalid audio parameter: {0}")]
    InvalidParameter(String),
    /// The capture stream failed after start (device unplugged, ...).
    #[error("audio device error: {0}")]
    DeviceError(String),
    /// The audio source was asked to act while not running (or vice versa).
    #[error("audio source is not running")]
    NotRunning,
}

/// ASR engine failures.
#[derive(Debug, thiserror::Error)]
pub enum AsrError {
    /// A model file is missing or unreadable.
    #[error("cannot read model file {path}: {source}")]
    ModelIo {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A model file was rejected by the engine (corrupt or wrong version).
    #[error("invalid model file {path}: {reason}")]
    ModelInvalid {
        /// Path that failed.
        path: PathBuf,
        /// Engine's rejection reason.
        reason: String,
    },
    /// The requested language is not provided by the loaded model.
    #[error(
        "language `{requested}` is not supported by the loaded model (it provides: {available})"
    )]
    UnsupportedLanguage {
        /// Language code that was requested.
        requested: String,
        /// Codes actually provided by the model file.
        available: String,
    },
    /// The engine was used after `finish`, or before any input.
    #[error("engine is not in a usable state for this call")]
    BadState,
    /// The engine failed at run time (mid-session push/finish failure).
    #[error("engine runtime error: {0}")]
    Runtime(String),
}

/// Session lifecycle failures.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// An operation was attempted in the wrong session state.
    #[error("invalid session transition: cannot {operation} while {state}")]
    InvalidTransition {
        /// Operation that was attempted (e.g. "push").
        operation: &'static str,
        /// Current session state.
        state: &'static str,
    },
    /// The engine failed mid-session.
    #[error(transparent)]
    Asr(#[from] AsrError),
    /// The session worker failed (engine error); the state machine is in
    /// [`FatalError`](crate::dictation::DictationState::FatalError) and
    /// the session must be restarted.
    #[error("session worker failed: {0}")]
    WorkerFailed(String),
}
