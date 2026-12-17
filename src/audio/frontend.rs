//! Audio front-end: DC-offset removal, an 80 Hz high-pass and a level meter.
//!
//! Runs on the consumer side, on mono `f32` at [`TARGET_SAMPLE_RATE`],
//! after the capture queue and before the ASR engine (and on the
//! `--transcribe` WAV path, so file benchmarks see the same signal as live
//! dictation). The resampler is linear, so filtering at 16 kHz after it is
//! equivalent to filtering at the device rate before it, and costs a third
//! of the work for a 48 kHz device.
//!
//! * [`DcBlocker`] — one-pole/one-zero DC blocker (`y = x - x1 + r*y1`),
//!   corner about 10 Hz: removes a constant offset from a cheap USB/laptop
//!   microphone without touching speech.
//! * [`HighPass`] — 2nd-order Butterworth (RBJ biquad, Q = 1/sqrt 2),
//!   default corner 80 Hz: removes rumble, desk thumps and mains hum below
//!   the speech band. Speech energy for Persian/English sits well above it.
//! * [`LevelMonitor`] — RMS/peak dBFS per chunk, a smoothed display level
//!   and a "too quiet" / "clipping" warning for the overlay.
//!
//! Everything is streaming: filter state is kept across chunks, so the
//! result does not depend on how the audio was split. Nothing here
//! allocates, locks or logs.

use super::TARGET_SAMPLE_RATE;

/// Front-end settings (from `[audio]` in the configuration).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrontEndConfig {
    /// Apply DC removal + high-pass before ASR.
    pub highpass: bool,
    /// High-pass corner frequency, Hz.
    pub highpass_hz: f32,
}

impl Default for FrontEndConfig {
    fn default() -> Self {
        Self {
            highpass: true,
            highpass_hz: 80.0,
        }
    }
}

impl FrontEndConfig {
    /// Front-end settings from the application configuration.
    pub fn from_audio(cfg: &crate::config::AudioConfig) -> Self {
        Self {
            highpass: cfg.highpass,
            highpass_hz: cfg.highpass_hz,
        }
    }
}

/// One-pole DC blocker: `y[n] = x[n] - x[n-1] + r * y[n-1]`.
#[derive(Debug, Clone, Copy)]
pub struct DcBlocker {
    r: f64,
    x1: f64,
    y1: f64,
}

impl DcBlocker {
    /// DC blocker with its corner near `corner_hz` at `sample_rate`.
    pub fn new(corner_hz: f32, sample_rate: u32) -> Self {
        let r = 1.0 - 2.0 * std::f64::consts::PI * f64::from(corner_hz) / f64::from(sample_rate);
        Self {
            r: r.clamp(0.9, 0.99999),
            x1: 0.0,
            y1: 0.0,
        }
    }

    /// Filter `buf` in place, keeping state for the next call.
    pub fn process(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            let x = f64::from(*s);
            let y = x - self.x1 + self.r * self.y1;
            self.x1 = x;
            self.y1 = y;
            *s = y as f32;
        }
    }

    /// Clear the state (new dictation episode).
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }
}

/// 2nd-order Butterworth high-pass (RBJ cookbook biquad, direct form I,
/// `f64` state so the low corner stays numerically clean).
#[derive(Debug, Clone, Copy)]
pub struct HighPass {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl HighPass {
    /// High-pass at `cutoff_hz` for audio at `sample_rate`.
    pub fn new(cutoff_hz: f32, sample_rate: u32) -> Self {
        let fs = f64::from(sample_rate);
        let f0 = f64::from(cutoff_hz).clamp(1.0, fs * 0.45);
        let w0 = 2.0 * std::f64::consts::PI * f0 / fs;
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 + cos) / 2.0 / a0,
            b1: -(1.0 + cos) / a0,
            b2: (1.0 + cos) / 2.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    /// Filter `buf` in place, keeping state for the next call.
    pub fn process(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            let x = f64::from(*s);
            let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
                - self.a1 * self.y1
                - self.a2 * self.y2;
            self.x2 = self.x1;
            self.x1 = x;
            self.y2 = self.y1;
            // Flush denormals so a long silence cannot slow the loop down.
            self.y1 = if y.abs() < 1e-30 { 0.0 } else { y };
            *s = y as f32;
        }
    }

    /// Clear the state (new dictation episode).
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
}

/// Level of one chunk of audio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChunkLevel {
    /// RMS in dBFS (full scale = 1.0), after DC removal when the front-end
    /// is on. [`SILENCE_DBFS`] for digital silence.
    pub rms_dbfs: f32,
    /// Absolute peak of the raw input in dBFS (before filtering, so
    /// clipping at the converter is seen as it happened).
    pub peak_dbfs: f32,
    /// Chunk length in milliseconds.
    pub duration_ms: f32,
}

/// Floor reported for digital silence.
pub const SILENCE_DBFS: f32 = -100.0;

/// Convert a linear amplitude to dBFS, floored at [`SILENCE_DBFS`].
pub fn to_dbfs(amplitude: f32) -> f32 {
    if amplitude <= 0.0 {
        return SILENCE_DBFS;
    }
    (20.0 * amplitude.log10()).max(SILENCE_DBFS)
}

/// Peak and RMS of `buf`, in linear units.
fn peak_and_rms(buf: &[f32]) -> (f32, f32) {
    if buf.is_empty() {
        return (0.0, 0.0);
    }
    let mut peak = 0.0f32;
    let mut sum = 0.0f64;
    for &s in buf {
        peak = peak.max(s.abs());
        sum += f64::from(s) * f64::from(s);
    }
    (peak, (sum / buf.len() as f64).sqrt() as f32)
}

/// The consumer-side front-end chain: DC blocker → high-pass, with a
/// per-chunk level reading.
#[derive(Debug, Clone)]
pub struct FrontEnd {
    enabled: bool,
    dc: DcBlocker,
    hpf: HighPass,
}

impl FrontEnd {
    /// Build the chain for 16 kHz mono audio.
    pub fn new(cfg: FrontEndConfig) -> Self {
        Self {
            enabled: cfg.highpass,
            dc: DcBlocker::new(10.0, TARGET_SAMPLE_RATE),
            hpf: HighPass::new(cfg.highpass_hz, TARGET_SAMPLE_RATE),
        }
    }

    /// Whether filtering is on (the level is measured either way).
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Filter `buf` in place (when enabled) and measure it.
    pub fn process(&mut self, buf: &mut [f32]) -> ChunkLevel {
        let (raw_peak, _) = peak_and_rms(buf);
        if self.enabled {
            self.dc.process(buf);
            self.hpf.process(buf);
        }
        let (_, rms) = peak_and_rms(buf);
        ChunkLevel {
            rms_dbfs: to_dbfs(rms),
            peak_dbfs: to_dbfs(raw_peak),
            duration_ms: buf.len() as f32 * 1000.0 / TARGET_SAMPLE_RATE as f32,
        }
    }

    /// Clear filter state (new dictation episode).
    pub fn reset(&mut self) {
        self.dc.reset();
        self.hpf.reset();
    }
}

/// Input-level problem worth showing to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelWarning {
    /// Even the loudest part of the last few seconds stayed below
    /// [`QUIET_DBFS`]: the microphone is muted, too far or too low.
    TooQuiet,
    /// The raw input reached full scale recently ([`CLIP_DBFS`]).
    Clipping,
}

/// RMS below which input counts as too quiet, dBFS.
pub const QUIET_DBFS: f32 = -45.0;
/// Raw peak at or above which input counts as clipping, dBFS.
pub const CLIP_DBFS: f32 = -0.1;
/// How long input must stay below [`QUIET_DBFS`] before warning, ms.
pub const QUIET_HOLD_MS: f32 = 4000.0;
/// How long a clipping warning stays up after the last clipped chunk, ms.
pub const CLIP_HOLD_MS: f32 = 2000.0;
/// Display release rate of the meter, dB per second.
const RELEASE_DB_PER_S: f32 = 30.0;

/// Turns per-chunk levels into a display level and a warning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelMonitor {
    display_dbfs: f32,
    quiet_ms: f32,
    clip_ms_left: f32,
}

impl Default for LevelMonitor {
    fn default() -> Self {
        Self {
            display_dbfs: SILENCE_DBFS,
            quiet_ms: 0.0,
            clip_ms_left: 0.0,
        }
    }
}

impl LevelMonitor {
    /// Fold one chunk in.
    pub fn update(&mut self, level: ChunkLevel) {
        // Fast attack, steady release: the bar follows speech without
        // flickering at the 16 ms repaint rate.
        let released = self.display_dbfs - RELEASE_DB_PER_S * level.duration_ms / 1000.0;
        self.display_dbfs = level.rms_dbfs.max(released).max(SILENCE_DBFS);
        if level.rms_dbfs < QUIET_DBFS {
            self.quiet_ms += level.duration_ms;
        } else {
            self.quiet_ms = 0.0;
        }
        if level.peak_dbfs >= CLIP_DBFS {
            self.clip_ms_left = CLIP_HOLD_MS;
        } else {
            self.clip_ms_left = (self.clip_ms_left - level.duration_ms).max(0.0);
        }
    }

    /// Smoothed level for the meter, dBFS.
    pub fn display_dbfs(&self) -> f32 {
        self.display_dbfs
    }

    /// Current warning; clipping wins over quiet.
    pub fn warning(&self) -> Option<LevelWarning> {
        if self.clip_ms_left > 0.0 {
            Some(LevelWarning::Clipping)
        } else if self.quiet_ms >= QUIET_HOLD_MS {
            Some(LevelWarning::TooQuiet)
        } else {
            None
        }
    }

    /// Clear everything (new dictation episode).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f32 = TARGET_SAMPLE_RATE as f32;

    fn sine(freq: f32, amp: f32, seconds: f32) -> Vec<f32> {
        let n = (FS * seconds) as usize;
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / FS).sin())
            .collect()
    }

    fn rms(buf: &[f32]) -> f32 {
        peak_and_rms(buf).1
    }

    /// Gain in dB of the default chain at `freq`, measured on the steady
    /// state (the first second is the filter settling).
    fn gain_db(freq: f32) -> f32 {
        let mut fe = FrontEnd::new(FrontEndConfig::default());
        let input = sine(freq, 0.5, 3.0);
        let mut out = input.clone();
        // Uneven chunks: state must carry across calls.
        let mut start = 0;
        for size in [1, 37, 160, 999, 2048].iter().cycle() {
            if start >= out.len() {
                break;
            }
            let end = (start + size).min(out.len());
            fe.process(&mut out[start..end]);
            start = end;
        }
        let skip = FS as usize;
        20.0 * (rms(&out[skip..]) / rms(&input[skip..])).log10()
    }

    #[test]
    fn dc_offset_is_removed() {
        let mut fe = FrontEnd::new(FrontEndConfig::default());
        // 1 kHz tone riding on a large DC offset.
        let mut buf: Vec<f32> = sine(1000.0, 0.1, 3.0).iter().map(|s| s + 0.3).collect();
        for chunk in buf.chunks_mut(512) {
            fe.process(chunk);
        }
        let tail = &buf[FS as usize..];
        let mean = tail.iter().map(|&s| f64::from(s)).sum::<f64>() / tail.len() as f64;
        assert!(mean.abs() < 1e-3, "residual DC {mean}");
        // The tone itself is kept.
        let tone = rms(tail);
        assert!((tone - 0.1 / 2f32.sqrt()).abs() < 0.005, "tone rms {tone}");
    }

    #[test]
    fn one_khz_passes_within_half_a_db() {
        let g = gain_db(1000.0);
        assert!(g.abs() < 0.5, "1 kHz gain {g} dB");
    }

    #[test]
    fn speech_band_is_flat() {
        for f in [300.0, 3000.0, 6000.0] {
            let g = gain_db(f);
            assert!(g.abs() < 0.5, "{f} Hz gain {g} dB");
        }
    }

    #[test]
    fn thirty_hz_is_attenuated() {
        // 2nd-order Butterworth at 80 Hz: about -17 dB at 30 Hz.
        let g = gain_db(30.0);
        assert!(g < -12.0, "30 Hz gain {g} dB");
    }

    #[test]
    fn mains_hum_is_reduced() {
        assert!(gain_db(50.0) < -7.0);
    }

    #[test]
    fn chunking_does_not_change_the_output() {
        let input: Vec<f32> = sine(440.0, 0.3, 0.5)
            .iter()
            .zip(sine(25.0, 0.2, 0.5))
            .map(|(a, b)| a + b + 0.05)
            .collect();
        let mut whole = input.clone();
        FrontEnd::new(FrontEndConfig::default()).process(&mut whole);
        let mut split = input.clone();
        let mut fe = FrontEnd::new(FrontEndConfig::default());
        for chunk in split.chunks_mut(97) {
            fe.process(chunk);
        }
        for (a, b) in whole.iter().zip(&split) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn disabled_front_end_passes_audio_untouched_but_still_meters() {
        let mut fe = FrontEnd::new(FrontEndConfig {
            highpass: false,
            highpass_hz: 80.0,
        });
        let input = vec![0.25f32; 1600];
        let mut buf = input.clone();
        let level = fe.process(&mut buf);
        assert_eq!(buf, input);
        assert!((level.rms_dbfs - to_dbfs(0.25)).abs() < 0.01);
        assert!((level.duration_ms - 100.0).abs() < 1e-3);
    }

    #[test]
    fn reset_clears_filter_state() {
        let mut fe = FrontEnd::new(FrontEndConfig::default());
        let mut buf = vec![0.5f32; 64];
        fe.process(&mut buf);
        fe.reset();
        let mut fresh = vec![0.5f32; 64];
        FrontEnd::new(FrontEndConfig::default()).process(&mut fresh);
        let mut again = vec![0.5f32; 64];
        fe.process(&mut again);
        assert_eq!(fresh, again);
    }

    #[test]
    fn dbfs_conversion() {
        assert_eq!(to_dbfs(0.0), SILENCE_DBFS);
        assert!((to_dbfs(1.0)).abs() < 1e-6);
        assert!((to_dbfs(0.5) + 6.0206).abs() < 1e-3);
    }

    #[test]
    fn level_reading_reports_rms_and_raw_peak() {
        let mut fe = FrontEnd::new(FrontEndConfig::default());
        let mut buf = sine(1000.0, 1.0, 0.1);
        let level = fe.process(&mut buf);
        assert!(level.peak_dbfs > -0.01, "peak {}", level.peak_dbfs);
        assert!(
            (level.rms_dbfs + 3.01).abs() < 1.0,
            "rms {} (sine at full scale is -3 dBFS)",
            level.rms_dbfs
        );
    }

    fn chunk(rms_dbfs: f32, peak_dbfs: f32, duration_ms: f32) -> ChunkLevel {
        ChunkLevel {
            rms_dbfs,
            peak_dbfs,
            duration_ms,
        }
    }

    #[test]
    fn quiet_warning_needs_sustained_low_input() {
        let mut m = LevelMonitor::default();
        for _ in 0..30 {
            m.update(chunk(-60.0, -50.0, 100.0));
        }
        assert_eq!(m.warning(), None, "3 s is not yet sustained");
        for _ in 0..10 {
            m.update(chunk(-60.0, -50.0, 100.0));
        }
        assert_eq!(m.warning(), Some(LevelWarning::TooQuiet));
        // Speech clears it at once.
        m.update(chunk(-25.0, -10.0, 100.0));
        assert_eq!(m.warning(), None);
    }

    #[test]
    fn clipping_warning_holds_then_clears() {
        let mut m = LevelMonitor::default();
        m.update(chunk(-6.0, 0.0, 100.0));
        assert_eq!(m.warning(), Some(LevelWarning::Clipping));
        for _ in 0..19 {
            m.update(chunk(-20.0, -6.0, 100.0));
        }
        assert_eq!(m.warning(), Some(LevelWarning::Clipping));
        m.update(chunk(-20.0, -6.0, 100.0));
        assert_eq!(m.warning(), None);
    }

    #[test]
    fn clipping_wins_over_quiet() {
        let mut m = LevelMonitor::default();
        for _ in 0..50 {
            m.update(chunk(-60.0, -50.0, 100.0));
        }
        m.update(chunk(-50.0, 0.0, 100.0));
        assert_eq!(m.warning(), Some(LevelWarning::Clipping));
    }

    #[test]
    fn display_level_attacks_fast_and_releases_slowly() {
        let mut m = LevelMonitor::default();
        m.update(chunk(-20.0, -10.0, 16.0));
        assert_eq!(m.display_dbfs(), -20.0);
        m.update(chunk(-80.0, -70.0, 100.0));
        assert!(
            (m.display_dbfs() + 23.0).abs() < 1e-3,
            "{}",
            m.display_dbfs()
        );
        m.reset();
        assert_eq!(m.display_dbfs(), SILENCE_DBFS);
        assert_eq!(m.warning(), None);
    }
}
