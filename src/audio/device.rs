//! Capture device abstraction.
//!
//! The traits here decouple the capture pipeline from any particular host
//! API: [`CaptureHost`] enumerates devices and opens input streams,
//! [`InputStream`] controls a running stream. The production implementation
//! is [`crate::audio::cpal_host::CpalHost`] (CPAL -> WASAPI on Windows);
//! [`crate::audio::mock::MockHost`] provides scripted devices and failure
//! injection for tests.
//!
//! All stream implementations must satisfy the callback contract described
//! in [`crate::audio`]: the data callback only converts, downmixes,
//! resamples and pushes into the bounded queue — no ASR, no UI, no disk
//! I/O, no logging, no unbounded allocation.

use crate::error::AudioError;

use super::convert::SampleFormat;
use super::queue::AudioQueue;
use std::sync::Arc;

/// Which input device to capture from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceSelector {
    /// The system default input device.
    Default,
    /// A device by exact name (case-insensitive match).
    Name(String),
}

impl DeviceSelector {
    /// Parse the `audio.device` config value: `"default"` or a device name.
    pub fn from_config(value: &str) -> Self {
        if value.eq_ignore_ascii_case("default") || value.trim().is_empty() {
            DeviceSelector::Default
        } else {
            DeviceSelector::Name(value.to_string())
        }
    }
}

/// One supported input format range of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupportedFormat {
    /// Lowest supported sample rate (Hz).
    pub min_rate: u32,
    /// Highest supported sample rate (Hz).
    pub max_rate: u32,
    /// Channel count for this range.
    pub channels: u16,
    /// Sample encoding.
    pub sample_format: SampleFormat,
}

/// Description of a capture device (enumeration result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Device name (stable identifier used by [`DeviceSelector::Name`]).
    pub name: String,
    /// Whether this is the system default input.
    pub is_default: bool,
    /// Maximum simultaneous input channels.
    pub max_input_channels: u16,
    /// The device's default input sample rate (Hz).
    pub default_sample_rate: u32,
    /// The device's default sample encoding.
    pub default_sample_format: SampleFormat,
    /// Format ranges the device advertises (may be empty if unknown).
    pub supported: Vec<SupportedFormat>,
}

/// The negotiated format of a live capture stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveFormat {
    /// Actual device sample rate in Hz (before resampling).
    pub sample_rate: u32,
    /// Actual channel count (before downmixing).
    pub channels: u16,
    /// Actual sample encoding (before conversion).
    pub sample_format: SampleFormat,
}

/// Preferences for stream setup. The pipeline always converts to mono
/// 16 kHz on its own; these only influence device negotiation.
#[derive(Debug, Clone, Copy, Default)]
pub struct StreamPrefs {
    /// Preferred callback period in milliseconds (hint; backends may pick
    /// their own buffer size).
    pub buffer_ms: u32,
}

/// Enumerates capture devices and opens input streams.
pub trait CaptureHost {
    /// List available input devices.
    fn devices(&self) -> Result<Vec<DeviceInfo>, AudioError>;

    /// Open (but do not start) an input stream on the selected device.
    ///
    /// The stream converts whatever the device delivers into mono `f32`
    /// at [`crate::audio::TARGET_SAMPLE_RATE`] and pushes it into `queue`.
    fn open_input(
        &self,
        selector: &DeviceSelector,
        prefs: &StreamPrefs,
        queue: Arc<AudioQueue>,
    ) -> Result<Box<dyn InputStream>, AudioError>;
}

/// A live capture stream. Start/stop are explicit; `stop` is idempotent.
///
/// `Send` is required so the session layer can move stream control to its
/// own thread (CPAL streams are `Send + Sync`).
pub trait InputStream: Send {
    /// Begin delivering audio to the queue.
    fn start(&mut self) -> Result<(), AudioError>;
    /// Stop delivering audio. Idempotent.
    fn stop(&mut self) -> Result<(), AudioError>;
    /// The negotiated device format (before conversion/resampling).
    fn active_format(&self) -> ActiveFormat;
    /// A fatal stream error observed since start (device lost, ...), if
    /// any. Purely informational; the caller decides how to react.
    fn poll_error(&self) -> Option<AudioError>;
}

/// Select a device from an enumeration result.
///
/// [`DeviceSelector::Default`] picks the device flagged `is_default`
/// (falling back to the first input device); [`DeviceSelector::Name`]
/// matches names case-insensitively.
pub fn pick_device<'a>(
    devices: &'a [DeviceInfo],
    selector: &DeviceSelector,
) -> Result<&'a DeviceInfo, AudioError> {
    match selector {
        DeviceSelector::Default => devices
            .iter()
            .find(|d| d.is_default)
            .or_else(|| devices.first())
            .ok_or_else(|| AudioError::DeviceNotFound("no input devices".into())),
        DeviceSelector::Name(name) => devices
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| AudioError::DeviceNotFound(name.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, is_default: bool) -> DeviceInfo {
        DeviceInfo {
            name: name.into(),
            is_default,
            max_input_channels: 2,
            default_sample_rate: 48_000,
            default_sample_format: SampleFormat::F32,
            supported: vec![],
        }
    }

    #[test]
    fn default_selector_prefers_default_flag() {
        let devices = vec![dev("a", false), dev("b", true), dev("c", false)];
        let picked = pick_device(&devices, &DeviceSelector::Default).unwrap();
        assert_eq!(picked.name, "b");
    }

    #[test]
    fn default_selector_falls_back_to_first() {
        let devices = vec![dev("a", false), dev("b", false)];
        let picked = pick_device(&devices, &DeviceSelector::Default).unwrap();
        assert_eq!(picked.name, "a");
    }

    #[test]
    fn name_selector_matches_case_insensitively() {
        let devices = vec![dev("Microphone (USB)", false)];
        let picked =
            pick_device(&devices, &DeviceSelector::Name("microphone (usb)".into())).unwrap();
        assert_eq!(picked.name, "Microphone (USB)");
    }

    #[test]
    fn missing_device_is_an_error() {
        let devices = vec![dev("a", true)];
        assert!(matches!(
            pick_device(&devices, &DeviceSelector::Name("nope".into())),
            Err(AudioError::DeviceNotFound(_))
        ));
        assert!(pick_device(&[], &DeviceSelector::Default).is_err());
    }

    #[test]
    fn config_value_parses() {
        assert_eq!(
            DeviceSelector::from_config("default"),
            DeviceSelector::Default
        );
        assert_eq!(
            DeviceSelector::from_config("DEFAULT"),
            DeviceSelector::Default
        );
        assert_eq!(
            DeviceSelector::from_config("Mic 1"),
            DeviceSelector::Name("Mic 1".into())
        );
    }
}
