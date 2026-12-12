//! Scripted capture host for tests.
//!
//! [`MockHost`] implements [`CaptureHost`] against in-memory device
//! descriptions and a pre-loaded sample tape. It covers:
//!
//! * device enumeration (including failure injection),
//! * device selection ([`DeviceSelector`]),
//! * opening/starting failures,
//! * a mid-stream device error,
//! * driving audio through the exact production pipeline
//!   (convert -> downmix -> resample -> bounded queue),
//! * clean start/stop and shutdown-policy behaviour.
//!
//! The mock never touches any real audio stack, so these tests run on
//! every platform in CI.

use std::sync::Arc;

use crate::error::AudioError;

use super::convert::{SampleFormat, ToF32};
use super::device::{
    ActiveFormat, CaptureHost, DeviceInfo, DeviceSelector, InputStream, StreamPrefs,
};
use super::pipeline::{AudioPipeline, PipelineSpec};
use super::queue::AudioQueue;

/// Scripted device description plus the samples it will "capture".
pub struct MockDevice {
    /// Device description returned by enumeration.
    pub info: DeviceInfo,
    /// The format the mock stream will report/negotiate.
    pub active: ActiveFormat,
    /// Interleaved samples delivered when the stream starts, converted
    /// according to `active.sample_format` (typed via the push helpers on
    /// [`MockTape`]).
    pub tape: MockTape,
}

/// A pre-loaded sample tape of one mock device.
#[derive(Default)]
pub struct MockTape {
    samples: Vec<f32>,
}

impl MockTape {
    /// Empty tape.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append interleaved samples of any supported type.
    pub fn push_typed<T: ToF32>(&mut self, interleaved: &[T]) {
        self.samples
            .extend(interleaved.iter().map(|s| s.to_f32_norm()));
    }

    /// Append raw 24-bit signed samples (sign-extended `i32`).
    pub fn push_i24_raw(&mut self, interleaved: &[i32]) {
        self.samples.extend(
            interleaved
                .iter()
                .map(|&s| super::convert::i24_raw_to_f32(s)),
        );
    }

    /// Append raw 24-bit unsigned samples (zero-extended `u32`).
    pub fn push_u24_raw(&mut self, interleaved: &[u32]) {
        self.samples.extend(
            interleaved
                .iter()
                .map(|&s| super::convert::u24_raw_to_f32(s)),
        );
    }

    fn take(&self) -> Vec<f32> {
        self.samples.clone()
    }
}

/// Failure injection switches for [`MockHost`].
#[derive(Debug, Default, Clone)]
pub struct MockFailures {
    /// Fail `devices()` with this message.
    pub enumerate: Option<String>,
    /// Fail `open_input()` with this message.
    pub open: Option<String>,
    /// Fail `InputStream::start()` with this message.
    pub start: Option<String>,
    /// Report this device error via `poll_error()` after start.
    pub runtime: Option<String>,
    /// Fail `InputStream::stop()` with this message (after flushing).
    pub stop: Option<String>,
}

/// Scripted capture host. See the module docs.
pub struct MockHost {
    devices: Vec<MockDevice>,
    failures: MockFailures,
}

impl MockHost {
    /// Build a host with the given scripted devices.
    pub fn new(devices: Vec<MockDevice>, failures: MockFailures) -> Self {
        Self { devices, failures }
    }

    /// A host with one default 48 kHz stereo F32 device named "mock-mic".
    pub fn with_default_device() -> Self {
        Self::new(
            vec![MockDevice {
                info: DeviceInfo {
                    name: "mock-mic".into(),
                    is_default: true,
                    max_input_channels: 2,
                    default_sample_rate: 48_000,
                    default_sample_format: SampleFormat::F32,
                    supported: vec![],
                },
                active: ActiveFormat {
                    sample_rate: 48_000,
                    channels: 2,
                    sample_format: SampleFormat::F32,
                },
                tape: MockTape::new(),
            }],
            MockFailures::default(),
        )
    }
}

impl CaptureHost for MockHost {
    fn devices(&self) -> Result<Vec<DeviceInfo>, AudioError> {
        if let Some(msg) = &self.failures.enumerate {
            return Err(AudioError::Enumerate(msg.clone()));
        }
        Ok(self.devices.iter().map(|d| d.info.clone()).collect())
    }

    fn open_input(
        &self,
        selector: &DeviceSelector,
        _prefs: &StreamPrefs,
        queue: Arc<AudioQueue>,
    ) -> Result<Box<dyn InputStream>, AudioError> {
        if let Some(msg) = &self.failures.open {
            return Err(AudioError::StartFailed {
                device: "mock".into(),
                reason: msg.clone(),
            });
        }
        let infos: Vec<DeviceInfo> = self.devices.iter().map(|d| d.info.clone()).collect();
        let picked = super::device::pick_device(&infos, selector)?;
        let dev = self
            .devices
            .iter()
            .find(|d| d.info.name == picked.name)
            .expect("pick_device returned a listed device");
        let pipeline = AudioPipeline::new(
            PipelineSpec {
                channels: dev.active.channels,
                sample_format: dev.active.sample_format,
                sample_rate: dev.active.sample_rate,
                max_frames: 8192,
                block_frames: 256,
            },
            Arc::clone(&queue),
        )?;
        Ok(Box::new(MockStream {
            name: dev.info.name.clone(),
            active: dev.active,
            tape: dev.tape.take(),
            pipeline: Some(pipeline),
            started: false,
            start_failure: self.failures.start.clone(),
            runtime_error: self.failures.runtime.clone(),
            stop_failure: self.failures.stop.clone(),
        }))
    }
}

struct MockStream {
    name: String,
    active: ActiveFormat,
    tape: Vec<f32>,
    pipeline: Option<AudioPipeline>,
    started: bool,
    start_failure: Option<String>,
    runtime_error: Option<String>,
    stop_failure: Option<String>,
}

impl MockStream {
    fn pipeline(&mut self) -> &mut AudioPipeline {
        self.pipeline.as_mut().expect("pipeline present until drop")
    }
}

impl InputStream for MockStream {
    fn start(&mut self) -> Result<(), AudioError> {
        if let Some(msg) = &self.start_failure {
            return Err(AudioError::StartFailed {
                device: self.name.clone(),
                reason: msg.clone(),
            });
        }
        if self.started {
            return Ok(());
        }
        self.started = true;
        // Deliver the whole tape through the production pipeline, in
        // callback-sized pushes.

        let mut offset = 0;
        while offset < self.tape.len() {
            let end = (offset + 1024).min(self.tape.len());
            let chunk = self.tape[offset..end].to_vec();
            self.pipeline().push_typed(&chunk);
            offset = end;
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        if self.started {
            self.started = false;
            self.pipeline().finish();
        }
        match &self.stop_failure {
            Some(msg) => Err(AudioError::DeviceError(msg.clone())),
            None => Ok(()),
        }
    }

    fn active_format(&self) -> ActiveFormat {
        self.active
    }

    fn poll_error(&self) -> Option<AudioError> {
        self.runtime_error
            .as_ref()
            .map(|m| AudioError::DeviceError(m.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue() -> Arc<AudioQueue> {
        AudioQueue::new(1 << 14)
    }

    fn drain(q: &AudioQueue) -> Vec<f32> {
        let mut out = Vec::new();
        q.drain_into(&mut out);
        out
    }

    #[test]
    fn enumeration_lists_scripted_devices() {
        let host = MockHost::with_default_device();
        let devices = host.devices().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "mock-mic");
        assert!(devices[0].is_default);
    }

    #[test]
    fn enumeration_failure_is_reported() {
        let host = MockHost::new(
            vec![],
            MockFailures {
                enumerate: Some("no audio stack".into()),
                ..Default::default()
            },
        );
        assert!(matches!(host.devices(), Err(AudioError::Enumerate(_))));
    }

    #[test]
    fn open_failure_is_reported() {
        let host = MockHost::new(
            vec![],
            MockFailures {
                open: Some("busy".into()),
                ..Default::default()
            },
        );
        let err = host
            .open_input(&DeviceSelector::Default, &StreamPrefs::default(), queue())
            .err()
            .expect("open must fail");
        assert!(matches!(err, AudioError::StartFailed { .. }));
    }

    #[test]
    fn start_failure_is_reported() {
        let mut host = MockHost::with_default_device();
        host.failures.start = Some("denied".into());
        let mut stream = host
            .open_input(&DeviceSelector::Default, &StreamPrefs::default(), queue())
            .unwrap();
        assert!(matches!(
            stream.start(),
            Err(AudioError::StartFailed { .. })
        ));
    }

    #[test]
    fn runtime_device_error_is_polled() {
        let mut host = MockHost::with_default_device();
        host.failures.runtime = Some("device unplugged".into());
        let stream = host
            .open_input(&DeviceSelector::Default, &StreamPrefs::default(), queue())
            .unwrap();
        assert!(matches!(
            stream.poll_error(),
            Some(AudioError::DeviceError(_))
        ));
    }

    #[test]
    fn tape_flows_through_pipeline_into_queue() {
        let q = queue();
        let mut dev = MockDevice {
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
            tape: MockTape::new(),
        };
        dev.tape.push_typed(&vec![0.5f32; 4800]); // 0.1 s DC
        let host = MockHost::new(vec![dev], MockFailures::default());
        let mut stream = host
            .open_input(
                &DeviceSelector::Default,
                &StreamPrefs::default(),
                Arc::clone(&q),
            )
            .unwrap();
        stream.start().unwrap();
        stream.stop().unwrap();
        let out = drain(&q);
        assert!(
            (1600.0 - out.len() as f64).abs() <= 3.0,
            "len {}",
            out.len()
        );
        for &s in &out[100..1400] {
            assert!((s - 0.5).abs() < 0.02, "dc: {s}");
        }
    }

    #[test]
    fn device_name_selection_works() {
        let mk = |name: &str, def: bool| MockDevice {
            info: DeviceInfo {
                name: name.into(),
                is_default: def,
                max_input_channels: 1,
                default_sample_rate: 16_000,
                default_sample_format: SampleFormat::I16,
                supported: vec![],
            },
            active: ActiveFormat {
                sample_rate: 16_000,
                channels: 1,
                sample_format: SampleFormat::I16,
            },
            tape: MockTape::new(),
        };
        let host = MockHost::new(
            vec![mk("speakers", false), mk("headset", true)],
            MockFailures::default(),
        );
        let q = queue();
        let stream = host
            .open_input(
                &DeviceSelector::Name("HeadSet".into()),
                &StreamPrefs::default(),
                Arc::clone(&q),
            )
            .unwrap();
        assert_eq!(stream.active_format().sample_rate, 16_000);
        // Not found:
        let err = host
            .open_input(
                &DeviceSelector::Name("nope".into()),
                &StreamPrefs::default(),
                q,
            )
            .err()
            .expect("open must fail");
        assert!(matches!(err, AudioError::DeviceNotFound(_)));
    }

    #[test]
    fn stop_is_idempotent() {
        let host = MockHost::with_default_device();
        let mut stream = host
            .open_input(&DeviceSelector::Default, &StreamPrefs::default(), queue())
            .unwrap();
        stream.start().unwrap();
        stream.stop().unwrap();
        stream.stop().unwrap();
    }
}
