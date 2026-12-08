//! Streaming polyphase windowed-sinc resampler.
//!
//! Converts a stream of mono `f32` samples at an arbitrary input rate to
//! an arbitrary output rate (the capture stack uses it for
//! `device rate -> 16 000 Hz`). Design goals, in order:
//!
//! 1. **Correctness**: a properly low-passed resampler — a Blackman-windowed
//!    sinc kernel with a precomputed polyphase table — so downsampling does
//!    not alias speech bands into the output (unlike linear interpolation).
//! 2. **Streaming**: state (kernel history + fractional position) carries
//!    across `process_into` calls, so chunk boundaries do not affect the
//!    output. Feeding the same samples in one call or in many produces the
//!    same samples.
//! 3. **Real-time safe**: after construction all buffers are preallocated
//!    for the caller's declared maximum chunk; `process_into` performs no
//!    allocation and no locking and is safe to call from an audio callback.
//!
//! The kernel spans `taps` input samples at `phases` fractional positions;
//! each phase row is DC-normalized so a constant input maps to the same
//! constant output (gain exactly 1 for DC).

use crate::error::AudioError;

/// Resampler construction parameters.
#[derive(Debug, Clone, Copy)]
pub struct ResamplerConfig {
    /// Input sample rate in Hz (must be > 0).
    pub input_rate: u32,
    /// Output sample rate in Hz (must be > 0).
    pub output_rate: u32,
    /// Kernel length in input samples (even, 4..=256). More taps = sharper
    /// filter rolloff at higher cost per output sample.
    pub taps: usize,
    /// Fractional table resolution (16..=4096).
    pub phases: usize,
    /// Largest input chunk `process_into` will ever receive. Buffers are
    /// sized from this so the callback path never allocates.
    pub max_input_chunk: usize,
}

impl Default for ResamplerConfig {
    fn default() -> Self {
        Self {
            input_rate: 48_000,
            output_rate: 16_000,
            taps: 64,
            phases: 512,
            max_input_chunk: 1024,
        }
    }
}

/// Streaming resampler. See the module docs.
pub struct StreamingResampler {
    /// Input samples per output sample (`input_rate / output_rate`).
    ratio: f64,
    taps: usize,
    half: usize,
    phases: usize,
    /// Polyphase table: `phases` rows of `taps` coefficients.
    kernel: Vec<f32>,
    /// Buffered input samples (history + pending).
    buf: Vec<f32>,
    /// Input-time coordinate of `buf[0]` (integral).
    buf_lo: i64,
    /// Input-time coordinate of the next output sample.
    next_out: f64,
    /// Total input samples appended (not counting flush padding).
    total_in: u64,
    /// Total output samples produced.
    total_out: u64,
}

fn blackman(t: f64, half: f64) -> f64 {
    if t.abs() > half {
        0.0
    } else {
        let x = std::f64::consts::PI * t / half;
        0.42 + 0.5 * x.cos() + 0.08 * (2.0 * x).cos()
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

impl StreamingResampler {
    /// Build a resampler. Errors on zero rates or out-of-range tap/phase
    /// counts.
    pub fn new(cfg: ResamplerConfig) -> Result<Self, AudioError> {
        if cfg.input_rate == 0 || cfg.output_rate == 0 {
            return Err(AudioError::InvalidParameter(
                "sample rates must be non-zero".into(),
            ));
        }
        if cfg.taps < 4 || cfg.taps > 256 || !cfg.taps.is_multiple_of(2) {
            return Err(AudioError::InvalidParameter(
                "taps must be even and within 4..=256".into(),
            ));
        }
        if cfg.phases < 16 || cfg.phases > 4096 {
            return Err(AudioError::InvalidParameter(
                "phases must be within 16..=4096".into(),
            ));
        }
        let ratio = f64::from(cfg.input_rate) / f64::from(cfg.output_rate);
        let half = cfg.taps / 2;
        // Cut-off at the output Nyquist, expressed in cycles per INPUT
        // sample; 0.5 for upsampling.
        let fc = (0.5 / ratio).min(0.5);

        let mut kernel = vec![0.0f32; cfg.phases * cfg.taps];
        for p in 0..cfg.phases {
            let frac = p as f64 / cfg.phases as f64;
            let row = &mut kernel[p * cfg.taps..(p + 1) * cfg.taps];
            let mut sum = 0.0f64;
            for (k, coeff) in row.iter_mut().enumerate() {
                let t = k as f64 - half as f64 + 1.0 - frac;
                let h = 2.0 * fc * sinc(2.0 * fc * t) * blackman(t, half as f64);
                *coeff = h as f32;
                sum += h;
            }
            // DC-normalize the row so constants pass with gain 1.
            if sum != 0.0 {
                let scale = 1.0 / sum;
                for c in row.iter_mut() {
                    *c = (*c as f64 * scale) as f32;
                }
            }
        }

        // Steady-state buffer: kernel history (taps) + one max chunk.
        let cap = cfg.taps + cfg.max_input_chunk.max(1) + 2;
        Ok(Self {
            ratio,
            taps: cfg.taps,
            half,
            phases: cfg.phases,
            kernel,
            buf: Vec::with_capacity(cap + cfg.taps * 2),
            buf_lo: 0,
            next_out: 0.0,
            total_in: 0,
            total_out: 0,
        })
    }

    /// Input samples consumed per output sample.
    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    /// Kernel support, in input samples (how far the output lags input).
    pub fn group_delay_input_samples(&self) -> usize {
        self.half
    }

    /// Upper bound on outputs produced from `input_len` inputs.
    pub fn max_output_for(&self, input_len: usize) -> usize {
        (input_len as f64 / self.ratio).ceil() as usize + 2
    }

    /// Total outputs produced so far.
    pub fn total_out(&self) -> u64 {
        self.total_out
    }

    /// Feed `input`, writing produced samples into `out`. Returns the
    /// number of samples written. `out.len()` must be at least
    /// [`max_output_for(input.len())`](Self::max_output_for) — callers size
    /// a scratch buffer once. Allocation-free.
    pub fn process_into(&mut self, input: &[f32], out: &mut [f32]) -> usize {
        self.append(input);
        self.emit(out, None)
    }

    /// Flush the tail at end of stream: zero-pads the kernel support and
    /// emits every output whose center falls inside the input range.
    /// Returns the number of samples written.
    pub fn finish_into(&mut self, out: &mut [f32]) -> usize {
        let end = self.total_in; // output centers must lie within real input
        self.buf.resize(self.buf.len() + self.taps + 2, 0.0);
        self.emit(out, Some(end))
    }

    /// Reset to the initial state (rates and kernel are kept).
    pub fn reset(&mut self) {
        self.buf.clear();
        self.buf_lo = 0;
        self.next_out = 0.0;
        self.total_in = 0;
        self.total_out = 0;
    }

    fn append(&mut self, input: &[f32]) {
        self.buf.extend_from_slice(input);
        self.total_in += input.len() as u64;
    }

    fn emit(&mut self, out: &mut [f32], limit_center: Option<u64>) -> usize {
        let mut produced = 0;
        let taps = self.taps;
        let half = self.half as i64;
        loop {
            if produced >= out.len() {
                break;
            }
            let center = self.next_out.floor();
            if let Some(limit) = limit_center {
                if (center as u64) >= limit {
                    break;
                }
            }
            // Right-most sample the kernel touches: floor(t) + half.
            let last_needed = center as i64 + half;
            let available_hi = self.buf_lo + self.buf.len() as i64 - 1;
            if last_needed > available_hi {
                break;
            }
            let frac = self.next_out - center;
            let mut p = (frac * self.phases as f64).round() as usize;
            if p >= self.phases {
                p = self.phases - 1;
            }
            let row = &self.kernel[p * taps..(p + 1) * taps];
            let base = center as i64 - half + 1;
            let mut acc = 0.0f64;
            for (k, &c) in row.iter().enumerate() {
                let t = base + k as i64;
                let idx = t - self.buf_lo;
                if idx >= 0 {
                    acc += f64::from(self.buf[idx as usize]) * f64::from(c);
                }
                // t < buf_lo can only happen before the very first sample
                // of the stream; those inputs are silence and contribute 0.
            }
            out[produced] = acc as f32;
            produced += 1;
            self.total_out += 1;
            self.next_out += self.ratio;

            // Trim consumed history: keep everything the next outputs
            // still need (their lower support starts at floor(next)-half+1).
            let keep_from = self.next_out.floor() as i64 - half;
            let skip = (keep_from - self.buf_lo).max(0) as usize;
            if skip > 0 {
                let skip = skip.min(self.buf.len());
                self.buf.drain(..skip);
                self.buf_lo += skip as i64;
            }
        }
        produced
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resampler(in_rate: u32, out_rate: u32) -> StreamingResampler {
        StreamingResampler::new(ResamplerConfig {
            input_rate: in_rate,
            output_rate: out_rate,
            taps: 64,
            phases: 512,
            max_input_chunk: 4096,
        })
        .unwrap()
    }

    fn process_all(r: &mut StreamingResampler, input: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; r.max_output_for(input.len()) + 16];
        let n = r.process_into(input, &mut out);
        out.truncate(n);
        out
    }

    #[test]
    fn rejects_bad_config() {
        assert!(
            StreamingResampler::new(ResamplerConfig {
                input_rate: 0,
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            StreamingResampler::new(ResamplerConfig {
                taps: 3,
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            StreamingResampler::new(ResamplerConfig {
                phases: 4,
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn same_rate_is_passthrough() {
        let input: Vec<f32> = (0..1000).map(|i| ((i as f32) * 0.01).sin() * 0.5).collect();
        let mut r = resampler(16_000, 16_000);
        let mut out = process_all(&mut r, &input);
        let mut tail = vec![0.0; 256];
        let n = r.finish_into(&mut tail);
        out.extend_from_slice(&tail[..n]);
        assert!(out.len() >= input.len() - 2, "len {}", out.len());
        for (a, b) in input.iter().zip(out.iter()) {
            assert!((a - b).abs() < 1e-4, "{a} !~ {b}");
        }
    }

    #[test]
    fn output_length_tracks_ratio() {
        let input = vec![0.1f32; 4800]; // 0.1 s at 48 kHz
        let mut r = resampler(48_000, 16_000);
        let mut out = process_all(&mut r, &input);
        let mut tail = vec![0.0; 256];
        let n = r.finish_into(&mut tail);
        out.extend_from_slice(&tail[..n]);
        assert!(
            (1600.0 - out.len() as f64).abs() <= 2.0,
            "len {}",
            out.len()
        );
    }

    #[test]
    fn chunked_equals_oneshot() {
        let input: Vec<f32> = (0..9999)
            .map(|i| ((i as f32) * 0.0037).sin() * 0.7 + ((i as f32) * 0.0131).cos() * 0.2)
            .collect();
        let one = process_all(&mut resampler(44_100, 16_000), &input);
        let mut r = resampler(44_100, 16_000);
        let mut chunked = Vec::new();
        let mut i = 0;
        let sizes = [1usize, 7, 64, 333, 1, 900, 512];
        let mut s = 0;
        while i < input.len() {
            let n = sizes[s % sizes.len()].min(input.len() - i);
            s += 1;
            let mut out = vec![0.0; r.max_output_for(n) + 4];
            let m = r.process_into(&input[i..i + n], &mut out);
            chunked.extend_from_slice(&out[..m]);
            i += n;
        }
        assert_eq!(one.len(), chunked.len());
        for (a, b) in one.iter().zip(chunked.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} !~ {b}");
        }
    }

    #[test]
    fn tone_survives_resampling() {
        // 440 Hz sine at 48 kHz -> 16 kHz: amplitude preserved, frequency
        // preserved (checked via correlation with the expected tone).
        let in_rate = 48_000.0f64;
        let out_rate = 16_000.0f64;
        let freq = 440.0f64;
        let secs = 1.0;
        let n_in = (in_rate * secs) as usize;
        let input: Vec<f32> = (0..n_in)
            .map(|i| (2.0 * std::f64::consts::PI * freq * i as f64 / in_rate).sin() as f32)
            .collect();
        let mut r = resampler(48_000, 16_000);
        let out = process_all(&mut r, &input);
        // Correlate with expected 440 Hz at 16 kHz over the settled region.
        let skip = 200;
        let mut dot = 0.0f64;
        let mut energy = 0.0f64;
        for (j, &y) in out.iter().enumerate().skip(skip).take(out.len() - 2 * skip) {
            let ref_y = (2.0 * std::f64::consts::PI * freq * j as f64 / out_rate).sin();
            dot += f64::from(y) * ref_y;
            energy += f64::from(y) * f64::from(y);
        }
        let ref_energy = (out.len() - 2 * skip) as f64 / 2.0;
        assert!(
            dot > 0.9 * ref_energy,
            "tone lost: dot={dot} ref={ref_energy}"
        );
        assert!(
            (energy - ref_energy).abs() < 0.05 * ref_energy,
            "gain drifted: energy={energy} ref={ref_energy}"
        );
    }

    #[test]
    fn downsampling_suppresses_alias_band() {
        // 1 kHz wanted + 14 kHz alias-prone tone at 48 kHz. After 16 kHz
        // resampling the 14 kHz tone must NOT appear as a 2 kHz alias
        // (|14-16| kHz) with any significant amplitude.
        let in_rate = 48_000.0f64;
        let out_rate = 16_000.0f64;
        let n_in = 48_000;
        let input: Vec<f32> = (0..n_in)
            .map(|i| {
                let t = i as f64 / in_rate;
                (2.0 * std::f64::consts::PI * 1000.0 * t).sin() as f32
                    + (2.0 * std::f64::consts::PI * 14_000.0 * t).sin() as f32
            })
            .collect();
        let mut r = resampler(48_000, 16_000);
        let out = process_all(&mut r, &input);
        let n = out.len();
        // Measure energy at 1 kHz (wanted) and 2 kHz (the alias) with
        // exact-bin DFT over an integer number of seconds.
        let measure = |freq_hz: f64| -> f64 {
            let mut re = 0.0f64;
            let mut im = 0.0f64;
            for (j, &y) in out.iter().enumerate().skip(400).take(n - 800) {
                let ph = 2.0 * std::f64::consts::PI * freq_hz * j as f64 / out_rate;
                re += f64::from(y) * ph.cos();
                im += f64::from(y) * ph.sin();
            }
            re * re + im * im
        };
        let wanted = measure(1000.0);
        let alias = measure(2000.0);
        assert!(wanted > 0.0);
        assert!(
            alias < 0.05 * wanted,
            "alias too strong: alias={alias} wanted={wanted}"
        );
    }

    #[test]
    fn finish_flushes_tail() {
        let input = vec![1.0f32; 3000];
        let mut r = resampler(48_000, 16_000);
        let mut mid = process_all(&mut r, &input);
        let mut tail = vec![0.0; 256];
        let n = r.finish_into(&mut tail);
        mid.extend_from_slice(&tail[..n]);
        // ~3000/3 = 1000 outputs total.
        assert!(
            (1000.0 - mid.len() as f64).abs() <= 3.0,
            "len {}",
            mid.len()
        );
        // The settled part of the DC input maps to DC 1.0.
        for &y in &mid[100..900] {
            assert!((y - 1.0).abs() < 0.02, "dc gain: {y}");
        }
    }

    #[test]
    fn reset_restarts_cleanly() {
        let input = vec![0.5f32; 1200];
        let mut r = resampler(48_000, 16_000);
        let a = process_all(&mut r, &input);
        r.reset();
        let b = process_all(&mut r, &input);
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert!((x - y).abs() < 1e-6);
        }
    }
}
