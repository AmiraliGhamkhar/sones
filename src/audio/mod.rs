//! Microphone capture: devices, format handling, buffering.
//!
//! This module implements the native capture subsystem:
//!
//! * [`device`] — device enumeration/selection traits over a host API,
//! * [`convert`] — all supported sample encodings to normalized `f32`,
//! * [`mono`] — safe multi-channel to mono downmix,
//! * [`resample`] — streaming windowed-sinc resampling to
//!   [`TARGET_SAMPLE_RATE`] (16 kHz for TinyASR),
//! * [`queue`] — bounded lock-free SPSC frame queue with drop accounting,
//! * [`pipeline`] — the callback-side chain convert -> downmix -> resample
//!   -> queue,
//! * [`frontend`] — consumer-side DC removal + 80 Hz high-pass and the
//!   input level meter (runs after the queue, before ASR),
//! * [`capture`] — session lifecycle (start/stop/device errors/shutdown),
//! * [`mock`] — scripted host used by the tests,
//! * [`cpal_host`] — the real host (CPAL -> WASAPI on Windows, ALSA on
//!   Linux), compiled with `--features cpal`.
//!
//! # Audio callback contract
//!
//! The real-time data callback of a capture stream must stay lightweight.
//! By construction the callback path only:
//!
//! 1. converts samples to `f32` ([`convert`]),
//! 2. downmixes to mono ([`mono`]),
//! 3. resamples into a preallocated scratch buffer ([`resample`]),
//! 4. copies frames into the bounded [`queue::AudioQueue`] (dropping and
//!    counting when full).
//!
//! It must never run ASR, render UI, perform disk I/O, log, or allocate.
//! All buffers are preallocated when the stream is opened; the queue is
//! bounded so overflow can never grow memory; and the queue operations are
//! lock-free. Failures inside the callback are surfaced through the
//! stream's error flag ([`device::InputStream::poll_error`]), not by
//! logging.

pub mod capture;
pub mod convert;
#[cfg(feature = "cpal")]
pub mod cpal_host;
pub mod device;
pub mod frontend;
pub mod mock;
pub mod mono;
pub mod pipeline;
pub mod queue;
pub mod resample;
pub mod source;
pub mod wav;

/// Sample rate of all audio handed to the ASR engine, in Hz (TinyASR's
/// required input rate).
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

pub use capture::{CaptureConfig, CaptureSession, ShutdownReport, start_capture};
pub use convert::SampleFormat;
pub use device::{
    ActiveFormat, CaptureHost, DeviceInfo, DeviceSelector, InputStream, StreamPrefs,
    SupportedFormat,
};
pub use frontend::{FrontEnd, FrontEndConfig, LevelMonitor, LevelWarning};
pub use queue::{AudioQueue, QueueStats, ShutdownPolicy};
pub use source::{AudioSink, AudioSource, AudioSpec, CHANNELS, NullAudioSource, SAMPLE_RATE_HZ};
pub use wav::{WavInfo, read_wav, read_wav_mono_16k};
