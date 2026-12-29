//! Sones — offline Persian/English medical dictation for Windows.
//!
//! Module boundaries (one owner per concern):
//!
//! - [`app`] — startup, wiring, main loop and graceful shutdown.
//! - [`audio`] — capture specification and the audio-source boundary.
//! - [`asr`] — speech-recognition engine boundary (TinyASR adapter + null engine).
//! - [`session`] — dictation session state machine and event routing.
//! - [`processing`] — deterministic text pipeline (normalize → terminology → …).
//! - [`cli`] — command-line front end of `sones.exe` and `sones-cli.exe`.
//! - [`windows`] — native Windows entry glue (console control handling,
//!   parent console, fatal-error message box).
//! - [`ui`] — UI boundary (overlay/control window in Phase 2+).
//! - [`license`] — third-party license inventory and distribution notices.
//! - [`config`] — TOML configuration loading and validation.
//! - [`diagnostics`] — structured logging (tracing) and build information.
//! - [`error`] — centralized error types for the whole crate.
//! - [`eval`] — real-speech evaluation tooling (`sones eval ...`).

#![deny(missing_docs)]
// Every `unsafe` block states the invariant it relies on (`// SAFETY:`);
// CI runs clippy with `-D warnings`, so a new undocumented block fails it.
#![warn(clippy::undocumented_unsafe_blocks)]

pub mod app;
pub mod asr;
pub mod audio;
pub mod cli;
pub mod config;
pub mod diagnostics;
pub mod dictation;
pub mod error;
pub mod eval;
pub mod injection;
pub mod license;
pub mod processing;
pub mod session;
pub mod ui;
pub mod windows;

pub use error::{Error, Result};
