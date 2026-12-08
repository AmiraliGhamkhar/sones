//! Multi-channel to mono downmix.
//!
//! Downmixing averages the interleaved channels of each frame in `f32`.
//! Averaging (rather than summing) keeps the result inside the input
//! range, so multi-channel input cannot overflow or clip; it is the
//! standard safe choice for speech input where channel content is
//! correlated (dual-mono) or sparse.

/// Downmix interleaved multi-channel samples to mono.
///
/// `interleaved` is `[frame0_ch0, frame0_ch1, ..., frame1_ch0, ...]`;
/// `channels` is the frame width (must be >= 1). Writes one sample per
/// complete input frame into `out` and returns the number of frames
/// written. Trailing samples that do not form a complete frame are
/// ignored. `out` must hold at least `interleaved.len() / channels`
/// samples.
pub fn downmix_to_mono(interleaved: &[f32], channels: usize, out: &mut [f32]) -> usize {
    assert!(channels >= 1, "channels must be >= 1");
    let frames = interleaved.len() / channels;
    assert!(out.len() >= frames, "output buffer too small");
    let scale = 1.0 / channels as f32;
    for (frame, dst) in interleaved[..frames * channels]
        .chunks_exact(channels)
        .zip(out.iter_mut())
    {
        let mut acc = 0.0f32;
        for &s in frame {
            acc += s;
        }
        *dst = acc * scale;
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-6, "{a} !~ {b}");
    }

    #[test]
    fn stereo_averages_channels() {
        let input = [1.0f32, -1.0, 0.5, 0.5, -0.25, 0.75];
        let mut out = [0.0f32; 3];
        let n = downmix_to_mono(&input, 2, &mut out);
        assert_eq!(n, 3);
        close(out[0], 0.0);
        close(out[1], 0.5);
        close(out[2], 0.25);
    }

    #[test]
    fn mono_is_identity() {
        let input = [0.1f32, -0.2, 0.3];
        let mut out = [0.0f32; 3];
        let n = downmix_to_mono(&input, 1, &mut out);
        assert_eq!(n, 3);
        for (a, b) in input.iter().zip(out.iter()) {
            close(*a, *b);
        }
    }

    #[test]
    fn three_channels_average() {
        let input = [1.0f32, 1.0, 1.0, -1.0, 0.0, 1.0];
        let mut out = [0.0f32; 2];
        let n = downmix_to_mono(&input, 3, &mut out);
        assert_eq!(n, 2);
        close(out[0], 1.0);
        close(out[1], 0.0);
    }

    #[test]
    fn dual_mono_stays_in_range() {
        // Averaging cannot leave the input range: no overflow for any
        // channel count.
        let input = [0.9f32; 16];
        let mut out = [0.0f32; 1];
        let n = downmix_to_mono(&input, 16, &mut out);
        assert_eq!(n, 1);
        close(out[0], 0.9);
    }

    #[test]
    fn trailing_partial_frame_ignored() {
        let input = [1.0f32, 2.0, 3.0];
        let mut out = [0.0f32; 2];
        let n = downmix_to_mono(&input, 2, &mut out);
        assert_eq!(n, 1);
        close(out[0], 1.5);
    }

    #[test]
    fn empty_input_writes_nothing() {
        let mut out = [0.0f32; 1];
        assert_eq!(downmix_to_mono(&[], 2, &mut out), 0);
    }
}
