//! Callback-side audio pipeline: convert -> downmix -> resample -> queue.
//!
//! One [`AudioPipeline`] lives inside the capture stream's data callback.
//! It turns whatever interleaved samples the device delivers into mono
//! `f32` at [`crate::audio::TARGET_SAMPLE_RATE`] and pushes them into the
//! bounded [`AudioQueue`].
//!
//! Real-time contract (enforced by construction):
//!
//! * all buffers are sized in [`AudioPipeline::new`] from the declared
//!   maximum callback size — `push_*` never allocates;
//! * processing runs in fixed [`PipelineSpec::block_frames`] sub-chunks so
//!   a long callback cannot grow any buffer;
//! * nothing here locks, logs, or touches the disk/ASR/UI.

use std::sync::Arc;

use crate::error::AudioError;

use super::TARGET_SAMPLE_RATE;
use super::convert::{self, SampleFormat, ToF32};
use super::queue::AudioQueue;
use super::resample::{ResamplerConfig, StreamingResampler};

/// Construction parameters for [`AudioPipeline`].
#[derive(Debug, Clone, Copy)]
pub struct PipelineSpec {
    /// Interleaved channel count of the device input (>= 1).
    pub channels: u16,
    /// Device sample encoding.
    pub sample_format: SampleFormat,
    /// Device sample rate in Hz.
    pub sample_rate: u32,
    /// Maximum frames one `push_*` call can carry. Buffers are sized from
    /// this; larger pushes are processed in one allocation-free sweep but
    /// require `push_*` to be called with at most this many frames to
    /// uphold the no-allocation guarantee. The capture layer chunks its
    /// callbacks accordingly.
    pub max_frames: usize,
    /// Sub-chunk size used between the resampler and the queue.
    pub block_frames: usize,
}

/// Per-stream counters (diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PipelineStats {
    /// Device frames consumed (interleaved frames, not samples).
    pub frames_in: u64,
    /// Samples pushed into the queue (mono, output rate).
    pub samples_out: u64,
    /// Samples dropped by the queue (overflows).
    pub samples_dropped: u64,
}

/// Convert/downmix/resample chain feeding one [`AudioQueue`]. See module
/// docs for the real-time contract.
pub struct AudioPipeline {
    channels: usize,
    block: usize,
    resampler: StreamingResampler,
    scratch_mono: Vec<f32>,
    scratch_out: Vec<f32>,
    queue: Arc<AudioQueue>,
    stats: PipelineStats,
}

impl AudioPipeline {
    /// Build the pipeline for the given device format. The queue must be
    /// the capture queue; it is shared with the consumer.
    pub fn new(spec: PipelineSpec, queue: Arc<AudioQueue>) -> Result<Self, AudioError> {
        if spec.channels == 0 {
            return Err(AudioError::InvalidParameter(
                "channels must be non-zero".into(),
            ));
        }
        if spec.sample_rate == 0 {
            return Err(AudioError::InvalidParameter(
                "sample_rate must be non-zero".into(),
            ));
        }
        let block = spec.block_frames.max(1);
        let resampler = StreamingResampler::new(ResamplerConfig {
            input_rate: spec.sample_rate,
            output_rate: TARGET_SAMPLE_RATE,
            taps: 64,
            phases: 512,
            max_input_chunk: block,
        })?;
        let scratch_out_len = resampler.max_output_for(block) + 4;
        Ok(Self {
            channels: spec.channels as usize,
            block,
            resampler,
            scratch_mono: vec![0.0; block],
            scratch_out: vec![0.0; scratch_out_len],
            queue,
            stats: PipelineStats::default(),
        })
    }

    /// Feed interleaved samples of any supported type. Processes at most
    /// `max_frames` frames per outer chunk; allocation-free.
    pub fn push_typed<T: ToF32>(&mut self, interleaved: &[T]) {
        let channels = self.channels;
        let frames = interleaved.len() / channels;
        self.stats.frames_in += frames as u64;
        let mut offset = 0;
        while offset < frames {
            let n = (frames - offset).min(self.block);
            let src = &interleaved[offset * channels..(offset + n) * channels];
            // Convert + downmix in one pass into the mono scratch.
            let dst = &mut self.scratch_mono[..n];
            let scale = 1.0 / channels as f32;
            for (frame, out) in src.chunks_exact(channels).zip(dst.iter_mut()) {
                let mut acc = 0.0f32;
                for &s in frame {
                    acc += s.to_f32_norm();
                }
                *out = acc * scale;
            }
            self.process_mono(n);
            offset += n;
        }
    }

    /// Feed raw 24-bit signed samples (sign-extended in `i32`, WASAPI
    /// 24-in-32 packing).
    pub fn push_i24_raw(&mut self, interleaved: &[i32]) {
        let channels = self.channels;
        let frames = interleaved.len() / channels;
        self.stats.frames_in += frames as u64;
        let mut offset = 0;
        while offset < frames {
            let n = (frames - offset).min(self.block);
            let src = &interleaved[offset * channels..(offset + n) * channels];
            let dst = &mut self.scratch_mono[..n];
            let scale = 1.0 / channels as f32;
            for (frame, out) in src.chunks_exact(channels).zip(dst.iter_mut()) {
                let mut acc = 0.0f32;
                for &s in frame {
                    acc += convert::i24_raw_to_f32(s);
                }
                *out = acc * scale;
            }
            self.process_mono(n);
            offset += n;
        }
    }

    /// Feed raw 24-bit unsigned samples (zero-extended in `u32`).
    pub fn push_u24_raw(&mut self, interleaved: &[u32]) {
        let channels = self.channels;
        let frames = interleaved.len() / channels;
        self.stats.frames_in += frames as u64;
        let mut offset = 0;
        while offset < frames {
            let n = (frames - offset).min(self.block);
            let src = &interleaved[offset * channels..(offset + n) * channels];
            let dst = &mut self.scratch_mono[..n];
            let scale = 1.0 / channels as f32;
            for (frame, out) in src.chunks_exact(channels).zip(dst.iter_mut()) {
                let mut acc = 0.0f32;
                for &s in frame {
                    acc += convert::u24_raw_to_f32(s);
                }
                *out = acc * scale;
            }
            self.process_mono(n);
            offset += n;
        }
    }

    /// Flush the resampler tail into the queue (end of stream).
    pub fn finish(&mut self) {
        loop {
            let n = self.resampler.finish_into(&mut self.scratch_out);
            if n == 0 {
                break;
            }
            let dropped = self.queue.try_push(&self.scratch_out[..n]);
            self.stats.samples_out += (n - dropped) as u64;
            self.stats.samples_dropped += dropped as u64;
        }
    }

    /// Stream counters.
    pub fn stats(&self) -> PipelineStats {
        self.stats
    }

    fn process_mono(&mut self, frames: usize) {
        let n = self
            .resampler
            .process_into(&self.scratch_mono[..frames], &mut self.scratch_out);
        let dropped = self.queue.try_push(&self.scratch_out[..n]);
        self.stats.samples_out += (n - dropped) as u64;
        self.stats.samples_dropped += dropped as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipeline(
        channels: u16,
        format: SampleFormat,
        rate: u32,
    ) -> (AudioPipeline, Arc<AudioQueue>) {
        let queue = AudioQueue::new(1 << 16);
        let p = AudioPipeline::new(
            PipelineSpec {
                channels,
                sample_format: format,
                sample_rate: rate,
                max_frames: 4096,
                block_frames: 256,
            },
            Arc::clone(&queue),
        )
        .unwrap();
        (p, queue)
    }

    #[test]
    fn stereo_i16_48k_becomes_mono_16k() {
        let (mut p, q) = pipeline(2, SampleFormat::I16, 48_000);
        // 480 stereo frames of DC = 0.5 full-scale i16.
        let v = (0.5 * 32768.0) as i16;
        let input = vec![v; 480 * 2];
        p.push_typed(&input);
        p.finish();
        assert_eq!(p.stats().frames_in, 480);
        // 480 frames at 48 kHz -> exactly 160 mono samples at 16 kHz.
        let mut out = vec![0.0; 1024];
        let n = q.pop(&mut out);
        assert!((158..=162).contains(&n), "n={n}");
        // Skip the kernel warm-up at the stream start and the flushed tail
        // at the end (partial kernel support on both edges).
        for &s in &out[12..n.saturating_sub(12)] {
            assert!((s - 0.5).abs() < 0.02, "dc: {s}");
        }
    }

    #[test]
    fn stereo_channels_are_averaged() {
        let (mut p, q) = pipeline(2, SampleFormat::F32, 48_000);
        // L = +0.5, R = -0.5 -> mono 0.0.
        let mut input = Vec::new();
        for _ in 0..1200 {
            input.push(0.5f32);
            input.push(-0.5f32);
        }
        p.push_typed(&input);
        let mut out = vec![0.0; 4096];
        let n = q.pop(&mut out);
        assert!(n > 0);
        for &s in &out[..n] {
            assert!(s.abs() < 1e-5, "leak: {s}");
        }
    }

    #[test]
    fn mono_i16_at_16k_passes_through() {
        let (mut p, q) = pipeline(1, SampleFormat::I16, 16_000);
        let input: Vec<i16> = (0..1600)
            .map(|i| (i as f32 * 0.01).sin() as i32 as i16 * 8)
            .collect();
        p.push_typed(&input);
        p.finish();
        let mut out = vec![0.0; 4096];
        let n = q.pop(&mut out);
        assert!((1595..=1600).contains(&n), "n={n}");
    }

    #[test]
    fn push_counts_frames_not_samples() {
        let (mut p, _q) = pipeline(3, SampleFormat::U8, 44_100);
        p.push_typed(&[128u8; 3 * 100]);
        assert_eq!(p.stats().frames_in, 100);
    }

    #[test]
    fn i24_raw_and_i16_agree_on_scaled_signal() {
        // Same physical signal via i24-in-i32 and i16 paths must produce
        // the same mono output (within the different quantization).
        let q1 = AudioQueue::new(1 << 14);
        let mut p1 = AudioPipeline::new(
            PipelineSpec {
                channels: 1,
                sample_format: SampleFormat::I24,
                sample_rate: 16_000,
                max_frames: 4096,
                block_frames: 256,
            },
            Arc::clone(&q1),
        )
        .unwrap();
        let q2 = AudioQueue::new(1 << 14);
        let mut p2 = AudioPipeline::new(
            PipelineSpec {
                channels: 1,
                sample_format: SampleFormat::I16,
                sample_rate: 16_000,
                max_frames: 4096,
                block_frames: 256,
            },
            Arc::clone(&q2),
        )
        .unwrap();
        let sig: Vec<f32> = (0..800).map(|i| (i as f32 * 0.02).sin() * 0.4).collect();
        let i24: Vec<i32> = sig.iter().map(|&s| (s * 8_388_608.0) as i32).collect();
        let i16v: Vec<i16> = sig.iter().map(|&s| (s * 32768.0) as i16).collect();
        p1.push_i24_raw(&i24);
        p2.push_typed(&i16v);
        let mut a = vec![0.0; 4096];
        let mut b = vec![0.0; 4096];
        let na = q1.pop(&mut a);
        let nb = q2.pop(&mut b);
        assert_eq!(na, nb);
        for i in 10..na {
            assert!((a[i] - b[i]).abs() < 1e-3, "i={i} {} vs {}", a[i], b[i]);
        }
    }

    #[test]
    fn oversized_push_still_processes_in_blocks() {
        let (mut p, q) = pipeline(2, SampleFormat::F32, 48_000);
        // 5000 frames > block_frames: must be split internally.
        p.push_typed(&vec![0.25f32; 5000 * 2]);
        p.finish();
        assert_eq!(p.stats().frames_in, 5000);
        let mut out = vec![0.0; 1 << 15];
        let mut total = 0;
        loop {
            let n = q.pop(&mut out[total..]);
            total += n;
            if n == 0 {
                break;
            }
        }
        assert!((1667.0 - total as f64).abs() <= 4.0, "total={total}");
    }

    #[test]
    fn invalid_spec_rejected() {
        let q = AudioQueue::new(64);
        assert!(
            AudioPipeline::new(
                PipelineSpec {
                    channels: 0,
                    sample_format: SampleFormat::F32,
                    sample_rate: 48_000,
                    max_frames: 64,
                    block_frames: 64,
                },
                q,
            )
            .is_err()
        );
    }
}
