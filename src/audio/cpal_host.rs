//! Real capture host backed by CPAL (WASAPI on Windows).
//!
//! Compiled with `--features cpal`. On Windows CPAL drives the WASAPI
//! backend; on Linux it drives ALSA (the same call sites, different
//! backend inside CPAL). Nothing in this module is Windows-specific code —
//! the WASAPI behaviour lives inside CPAL — but the product target is
//! Windows and real-device behaviour is only ever claimed after on-device
//! Windows testing.
//!
//! The data callback built here obeys the module-level real-time contract
//! ([`crate::audio`]): it only feeds a preallocated [`AudioPipeline`].

use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SizedSample};

use crate::error::AudioError;

use super::convert::{SampleFormat, ToF32};
use super::device::{
    ActiveFormat, CaptureHost, DeviceInfo, DeviceSelector, InputStream, StreamPrefs,
    SupportedFormat,
};
use super::pipeline::{AudioPipeline, PipelineSpec};
use super::queue::AudioQueue;

/// CPAL-backed capture host (WASAPI on Windows).
pub struct CpalHost {
    host: cpal::Host,
}

impl CpalHost {
    /// Connect to the default CPAL host for this platform.
    pub fn new() -> Self {
        Self {
            host: cpal::default_host(),
        }
    }
}

impl Default for CpalHost {
    fn default() -> Self {
        Self::new()
    }
}

fn map_err(context: &str, err: cpal::Error) -> AudioError {
    AudioError::StartFailed {
        device: context.to_string(),
        reason: err.to_string(),
    }
}

fn our_sample_format(fmt: cpal::SampleFormat) -> Option<SampleFormat> {
    match fmt {
        cpal::SampleFormat::I8 => Some(SampleFormat::I8),
        cpal::SampleFormat::I16 => Some(SampleFormat::I16),
        cpal::SampleFormat::I24 => Some(SampleFormat::I24),
        cpal::SampleFormat::I32 => Some(SampleFormat::I32),
        cpal::SampleFormat::I64 => Some(SampleFormat::I64),
        cpal::SampleFormat::U8 => Some(SampleFormat::U8),
        cpal::SampleFormat::U16 => Some(SampleFormat::U16),
        cpal::SampleFormat::U24 => Some(SampleFormat::U24),
        cpal::SampleFormat::U32 => Some(SampleFormat::U32),
        cpal::SampleFormat::U64 => Some(SampleFormat::U64),
        cpal::SampleFormat::F32 => Some(SampleFormat::F32),
        cpal::SampleFormat::F64 => Some(SampleFormat::F64),
        // DSD encodings cannot be treated as PCM here.
        _ => None,
    }
}

// Map CPAL's 24-bit newtypes onto the shared conversion trait so the
// pipeline handles every sized sample type uniformly.
impl ToF32 for cpal::I24 {
    fn to_f32_norm(self) -> f32 {
        self.to_sample::<f32>()
    }
}

impl ToF32 for cpal::U24 {
    fn to_f32_norm(self) -> f32 {
        self.to_sample::<f32>()
    }
}

impl CaptureHost for CpalHost {
    fn devices(&self) -> Result<Vec<DeviceInfo>, AudioError> {
        let default = self.host.default_input_device();
        let default_name = default.as_ref().and_then(|d| device_name(d).ok());
        let mut infos = Vec::new();
        let iter = self
            .host
            .input_devices()
            .map_err(|e| AudioError::Enumerate(e.to_string()))?;
        for dev in iter {
            let name = match device_name(&dev) {
                Ok(n) => n,
                Err(_) => continue,
            };
            let default_cfg = dev.default_input_config().ok();
            let supported = dev
                .supported_input_configs()
                .map(|it| {
                    it.filter_map(|r| {
                        let fmt = our_sample_format(r.sample_format())?;
                        Some(SupportedFormat {
                            min_rate: r.min_sample_rate(),
                            max_rate: r.max_sample_rate(),
                            channels: r.channels(),
                            sample_format: fmt,
                        })
                    })
                    .collect()
                })
                .unwrap_or_default();
            let is_default = default_name.as_deref() == Some(name.as_str());
            infos.push(DeviceInfo {
                name,
                is_default,
                max_input_channels: default_cfg.as_ref().map(|c| c.channels()).unwrap_or(0),
                default_sample_rate: default_cfg.as_ref().map(|c| c.sample_rate()).unwrap_or(0),
                default_sample_format: default_cfg
                    .as_ref()
                    .and_then(|c| our_sample_format(c.sample_format()))
                    .unwrap_or(SampleFormat::F32),
                supported,
            });
        }
        Ok(infos)
    }

    fn open_input(
        &self,
        selector: &DeviceSelector,
        prefs: &StreamPrefs,
        queue: Arc<AudioQueue>,
    ) -> Result<Box<dyn InputStream>, AudioError> {
        let devices = self.devices()?;
        let picked = super::device::pick_device(&devices, selector)?;
        let name = picked.name.clone();

        let dev = if selector == &DeviceSelector::Default {
            self.host
                .default_input_device()
                .ok_or_else(|| AudioError::DeviceNotFound(name.clone()))?
        } else {
            let iter = self
                .host
                .input_devices()
                .map_err(|e| AudioError::Enumerate(e.to_string()))?;
            let mut found = None;
            for d in iter {
                if device_name(&d).ok().as_deref() == Some(name.as_str()) {
                    found = Some(d);
                    break;
                }
            }
            found.ok_or_else(|| AudioError::DeviceNotFound(name.clone()))?
        };

        let supported = dev.default_input_config().map_err(|e| map_err(&name, e))?;
        let active = ActiveFormat {
            sample_rate: supported.sample_rate(),
            channels: supported.channels(),
            sample_format: our_sample_format(supported.sample_format()).ok_or_else(|| {
                AudioError::UnsupportedFormat(format!("{:?}", supported.sample_format()))
            })?,
        };
        let mut stream_config: cpal::StreamConfig = supported.config();
        if prefs.buffer_ms > 0 {
            let frames = stream_config.sample_rate * prefs.buffer_ms / 1000;
            stream_config.buffer_size = cpal::BufferSize::Fixed(frames.max(64));
        }

        let pipeline = AudioPipeline::new(
            PipelineSpec {
                channels: active.channels,
                sample_format: active.sample_format,
                sample_rate: active.sample_rate,
                max_frames: (stream_config.sample_rate as usize * 2 / 10).max(256),
                block_frames: 256,
            },
            Arc::clone(&queue),
        )?;

        let error_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let stream = match supported.sample_format() {
            cpal::SampleFormat::I8 => {
                build::<i8>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::I16 => {
                build::<i16>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::I24 => {
                build::<cpal::I24>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::I32 => {
                build::<i32>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::I64 => {
                build::<i64>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::U8 => {
                build::<u8>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::U16 => {
                build::<u16>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::U24 => {
                build::<cpal::U24>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::U32 => {
                build::<u32>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::U64 => {
                build::<u64>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::F32 => {
                build::<f32>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            cpal::SampleFormat::F64 => {
                build::<f64>(&dev, &stream_config, pipeline, &error_slot, &name)?
            }
            other => {
                return Err(AudioError::UnsupportedFormat(format!("{other:?}")));
            }
        };

        Ok(Box::new(CpalStream {
            stream,
            active,
            error_slot,
        }))
    }
}

fn device_name(dev: &cpal::Device) -> Result<String, AudioError> {
    dev.description()
        .map(|d| d.name().to_string())
        .or_else(|_| dev.id().map(|id| format!("{id:?}")))
        .map_err(|e| AudioError::Enumerate(e.to_string()))
}

#[allow(clippy::too_many_arguments)]
fn build<T>(
    dev: &cpal::Device,
    config: &cpal::StreamConfig,
    mut pipeline: AudioPipeline,
    error_slot: &Arc<Mutex<Option<String>>>,
    name: &str,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + ToF32,
{
    let slot = Arc::clone(error_slot);
    let stream = dev.build_input_stream::<T, _, _>(
        *config,
        move |data: &[T], _info| {
            // Real-time contract: conversion + queue push only. No
            // allocation (buffers are preallocated), no locking, no I/O.
            pipeline.push_typed(data);
        },
        move |err| {
            if let Ok(mut slot) = slot.lock() {
                if slot.is_none() {
                    *slot = Some(err.to_string());
                }
            }
        },
        None,
    );
    stream.map_err(|e| AudioError::StartFailed {
        device: name.to_string(),
        reason: e.to_string(),
    })
}

struct CpalStream {
    stream: cpal::Stream,
    active: ActiveFormat,
    error_slot: Arc<Mutex<Option<String>>>,
}

impl InputStream for CpalStream {
    fn start(&mut self) -> Result<(), AudioError> {
        self.stream.play().map_err(|e| AudioError::StartFailed {
            device: "stream".into(),
            reason: e.to_string(),
        })?;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        // Pause, never drop: stopping must be idempotent and safe to call
        // after a device error. A pause failure after the device already
        // reported an error is expected (the device is gone). Any other
        // failure is reported, because the microphone may still be open.
        match self.stream.pause() {
            Ok(()) => Ok(()),
            Err(err) => {
                if self.poll_error().is_some() {
                    tracing::debug!(error = %err, "pause after device error");
                    Ok(())
                } else {
                    tracing::warn!(error = %err, "audio stream pause failed");
                    Err(AudioError::DeviceError(format!(
                        "stream pause failed: {err}"
                    )))
                }
            }
        }
    }

    fn active_format(&self) -> ActiveFormat {
        self.active
    }

    fn poll_error(&self) -> Option<AudioError> {
        self.error_slot
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|m| AudioError::DeviceError(m.clone())))
    }
}
