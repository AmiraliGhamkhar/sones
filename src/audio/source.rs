//! Engine-facing audio source boundary (Phase 1 API, kept while the
//! Phase 2 capture stack grows behind [`crate::audio`]).
//!
//! The engine consumes mono `f32` samples at 16 kHz (TinyASR's fixed input
//! format). This module owns that contract ([`AudioSpec`]), the
//! [`AudioSource`] boundary, and a null source for tests and dry runs.

use std::fmt;

use crate::error::AudioError;

/// Sample rate required by the ASR engine (mono, f32 in [-1, 1]).
pub const SAMPLE_RATE_HZ: u32 = 16_000;

/// Channel count required by the ASR engine.
pub const CHANNELS: u16 = 1;

/// Format of the audio stream handed to the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioSpec {
    /// Sample rate in Hz (always [`SAMPLE_RATE_HZ`] for the engine).
    pub sample_rate_hz: u32,
    /// Channel count (always [`CHANNELS`]).
    pub channels: u16,
    /// Capture block size in milliseconds.
    pub block_ms: u64,
}

impl AudioSpec {
    /// Build the engine-facing spec from configuration values.
    pub fn new(block_ms: u64) -> Self {
        Self {
            sample_rate_hz: SAMPLE_RATE_HZ,
            channels: CHANNELS,
            block_ms,
        }
    }

    /// Samples per capture block.
    pub fn block_samples(&self) -> usize {
        (self.sample_rate_hz as u64 * self.block_ms / 1000) as usize * self.channels as usize
    }

    /// Seconds represented by `samples` interleaved frames.
    pub fn seconds_of(&self, samples: usize) -> f32 {
        samples as f32 / (self.sample_rate_hz as f32 * self.channels as f32)
    }
}

impl Default for AudioSpec {
    fn default() -> Self {
        Self::new(80)
    }
}

impl fmt::Display for AudioSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} Hz, {} ch, {} ms blocks",
            self.sample_rate_hz, self.channels, self.block_ms
        )
    }
}

/// Sink receiving captured samples (called from the capture thread).
pub type AudioSink = Box<dyn FnMut(&[f32]) + Send>;

/// A capture device that produces engine-ready samples.
pub trait AudioSource: Send {
    /// Human-readable device name for diagnostics.
    fn name(&self) -> &str;
    /// The format this source delivers (already converted to [`AudioSpec`]).
    fn spec(&self) -> AudioSpec;
    /// Start capturing; `sink` receives interleaved f32 blocks.
    fn start(&mut self, sink: AudioSink) -> Result<(), AudioError>;
    /// Stop capturing and release the device. Idempotent.
    fn stop(&mut self) -> Result<(), AudioError>;
}

/// Source that produces no audio. Used in tests and for `asr.engine = "null"`.
#[derive(Debug)]
pub struct NullAudioSource {
    spec: AudioSpec,
    running: bool,
}

impl NullAudioSource {
    /// Create a null source with the given spec.
    pub fn new(spec: AudioSpec) -> Self {
        Self {
            spec,
            running: false,
        }
    }

    /// Whether `start` has been called without a matching `stop`.
    pub fn is_running(&self) -> bool {
        self.running
    }
}

impl AudioSource for NullAudioSource {
    fn name(&self) -> &str {
        "null"
    }

    fn spec(&self) -> AudioSpec {
        self.spec
    }

    fn start(&mut self, _sink: AudioSink) -> Result<(), AudioError> {
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        self.running = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_matches_engine_contract() {
        let spec = AudioSpec::new(80);
        assert_eq!(spec.sample_rate_hz, 16_000);
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.block_samples(), 1280);
        assert!((spec.seconds_of(16_000) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn null_source_lifecycle() {
        let mut src = NullAudioSource::new(AudioSpec::default());
        assert!(!src.is_running());
        src.start(Box::new(|_| {})).unwrap();
        assert!(src.is_running());
        src.stop().unwrap();
        src.stop().unwrap(); // idempotent
        assert!(!src.is_running());
    }
}
