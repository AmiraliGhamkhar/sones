//! Capture session lifecycle: start, stop, device errors, shutdown policy.
//!
//! [`start_capture`] wires a [`CaptureHost`] into a running capture
//! session: it opens the selected device, starts delivery into a fresh
//! bounded [`AudioQueue`], and returns a [`CaptureSession`] handle. The
//! handle reports stream errors and the negotiated format, and its
//! [`CaptureSession::stop`] applies the session shutdown policy
//! ([`ShutdownPolicy::Drain`] leaves queued audio for the consumer,
//! [`ShutdownPolicy::Discard`] drops it) while returning full accounting
//! for diagnostics.

use std::sync::Arc;

use crate::error::AudioError;

use super::device::{ActiveFormat, CaptureHost, DeviceSelector, InputStream, StreamPrefs};
use super::queue::{AudioQueue, QueueStats, ShutdownPolicy};

/// How to set up a capture session.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// Which microphone to use.
    pub selector: DeviceSelector,
    /// What to do with queued-but-unread audio at stop.
    pub shutdown: ShutdownPolicy,
    /// Queue capacity in mono frames at 16 kHz (bounded by construction).
    pub queue_capacity_frames: usize,
    /// Callback period hint for the backend (milliseconds).
    pub buffer_ms: u32,
}

impl CaptureConfig {
    /// Build a capture setup from the application `[audio]` config.
    pub fn from_audio(cfg: &crate::config::AudioConfig) -> Self {
        Self {
            selector: DeviceSelector::from_config(&cfg.device),
            shutdown: cfg.shutdown,
            // 16 kHz mono is the post-resample rate of the queue.
            queue_capacity_frames: (cfg.queue_capacity_ms as usize) * 16,
            buffer_ms: cfg.block_ms as u32,
        }
    }
}

impl Default for CaptureConfig {
    fn default() -> Self {
        // 2 s of 16 kHz mono keeps latency bounded while surviving short
        // consumer stalls without dropping audio.
        Self {
            selector: DeviceSelector::Default,
            shutdown: ShutdownPolicy::Drain,
            queue_capacity_frames: 32_000,
            buffer_ms: 80,
        }
    }
}

/// Accounting returned by [`CaptureSession::stop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownReport {
    /// Queue counters at shutdown.
    pub stats: QueueStats,
    /// Frames left in the queue for the consumer ([`ShutdownPolicy::Drain`]).
    pub remaining_frames: u64,
    /// Frames dropped by the discard policy ([`ShutdownPolicy::Discard`]).
    pub discarded_frames: u64,
}

/// A running capture session. See the module docs.
pub struct CaptureSession {
    stream: Box<dyn InputStream>,
    queue: Arc<AudioQueue>,
    shutdown: ShutdownPolicy,
}

impl CaptureSession {
    /// The bounded queue receiving mono 16 kHz frames.
    pub fn queue(&self) -> &Arc<AudioQueue> {
        &self.queue
    }

    /// The negotiated device format (before conversion/resampling).
    pub fn active_format(&self) -> ActiveFormat {
        self.stream.active_format()
    }

    /// A fatal device error observed since start, if any.
    pub fn poll_error(&self) -> Option<AudioError> {
        self.stream.poll_error()
    }

    /// Stop capture and apply the shutdown policy. Idempotent on the
    /// stream (the queue policy runs once).
    pub fn stop(mut self) -> Result<ShutdownReport, AudioError> {
        self.stream.stop()?;
        self.queue.close();
        let (remaining, discarded) = match self.shutdown {
            ShutdownPolicy::Drain => (self.queue.depth() as u64, 0),
            ShutdownPolicy::Discard => (0, self.queue.discard_all()),
        };
        Ok(ShutdownReport {
            stats: self.queue.stats(),
            remaining_frames: remaining,
            discarded_frames: discarded,
        })
    }
}

/// Open and start capture on `host` per `cfg`.
pub fn start_capture<H: CaptureHost>(
    host: &H,
    cfg: &CaptureConfig,
) -> Result<CaptureSession, AudioError> {
    let queue = AudioQueue::new(cfg.queue_capacity_frames);
    let prefs = StreamPrefs {
        buffer_ms: cfg.buffer_ms,
    };
    let mut stream = host.open_input(&cfg.selector, &prefs, Arc::clone(&queue))?;
    // On start failure nothing was delivered: the stream is dropped with
    // no shutdown-policy work.
    stream.start()?;
    Ok(CaptureSession {
        stream,
        queue,
        shutdown: cfg.shutdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::convert::SampleFormat;
    use crate::audio::device::{ActiveFormat, DeviceInfo};
    use crate::audio::mock::{MockDevice, MockFailures, MockHost, MockTape};

    fn device_with_tape(frames: usize) -> MockDevice {
        let mut tape = MockTape::new();
        tape.push_typed(&vec![0.5f32; frames]);
        MockDevice {
            info: DeviceInfo {
                name: "mic".into(),
                is_default: true,
                max_input_channels: 1,
                default_sample_rate: 48_000,
                default_sample_format: SampleFormat::F32,
                supported: vec![],
            },
            active: ActiveFormat {
                sample_rate: 48_000,
                channels: 1,
                sample_format: SampleFormat::F32,
            },
            tape,
        }
    }

    #[test]
    fn start_delivers_and_drain_keeps_audio() {
        let host = MockHost::new(vec![device_with_tape(4800)], MockFailures::default());
        let cfg = CaptureConfig {
            shutdown: ShutdownPolicy::Drain,
            ..Default::default()
        };
        let session = start_capture(&host, &cfg).unwrap();
        assert_eq!(session.active_format().sample_rate, 48_000);
        assert!(session.poll_error().is_none());
        let report = session.stop().unwrap();
        // 4800 frames at 48 kHz -> ~1600 at 16 kHz, all still queued.
        assert!((1600.0 - report.remaining_frames as f64).abs() <= 3.0);
        assert_eq!(report.discarded_frames, 0);
        assert_eq!(report.stats.overruns, 0);
    }

    #[test]
    fn discard_policy_drops_queued_audio() {
        let host = MockHost::new(vec![device_with_tape(4800)], MockFailures::default());
        let cfg = CaptureConfig {
            shutdown: ShutdownPolicy::Discard,
            ..Default::default()
        };
        let session = start_capture(&host, &cfg).unwrap();
        let report = session.stop().unwrap();
        assert_eq!(report.remaining_frames, 0);
        assert!(
            report.discarded_frames > 1500,
            "got {}",
            report.discarded_frames
        );
    }

    #[test]
    fn stop_reports_overflow_accounting() {
        let host = MockHost::new(vec![device_with_tape(48_000)], MockFailures::default());
        let cfg = CaptureConfig {
            shutdown: ShutdownPolicy::Drain,
            queue_capacity_frames: 1024,
            ..Default::default()
        };
        let session = start_capture(&host, &cfg).unwrap();
        let report = session.stop().unwrap();
        // ~16000 samples were produced into a 1024-frame queue.
        assert!(report.stats.overruns >= 1);
        assert!(report.stats.dropped_frames > 0);
        assert!(report.stats.max_depth_frames <= 1024);
    }

    #[test]
    fn start_failure_propagates() {
        let host = MockHost::new(
            vec![device_with_tape(0)],
            MockFailures {
                start: Some("nope".into()),
                ..Default::default()
            },
        );
        assert!(start_capture(&host, &CaptureConfig::default()).is_err());
    }

    #[test]
    fn open_failure_propagates() {
        let host = MockHost::new(
            vec![device_with_tape(0)],
            MockFailures {
                open: Some("busy".into()),
                ..Default::default()
            },
        );
        assert!(start_capture(&host, &CaptureConfig::default()).is_err());
    }

    #[test]
    fn runtime_error_surfaces_on_session() {
        let host = MockHost::new(
            vec![device_with_tape(0)],
            MockFailures {
                runtime: Some("unplugged".into()),
                ..Default::default()
            },
        );
        let session = start_capture(&host, &CaptureConfig::default()).unwrap();
        assert!(matches!(
            session.poll_error(),
            Some(AudioError::DeviceError(_))
        ));
    }
}
