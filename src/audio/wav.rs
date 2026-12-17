//! Minimal RIFF/WAVE reader for local audio test assets.
//!
//! `--transcribe <file.wav>` and the offline tests feed recordings
//! through the same capture chain as the microphone: decode the file to
//! normalized interleaved `f32`, downmix to mono ([`crate::audio::mono`])
//! and resample to 16 kHz ([`crate::audio::resample`]) when needed.
//!
//! Supported: PCM 8/16/24/32-bit integer, IEEE float 32/64-bit, mono or
//! multi-channel (mean downmix), any sample rate, `WAVE_FORMAT_EXTENSIBLE`
//! wrappers. Everything else is rejected explicitly.

use std::path::Path;

use crate::error::AudioError;

use super::TARGET_SAMPLE_RATE;
use super::convert::{ToF32, i24_raw_to_f32, u24_raw_to_f32};
use super::mono::downmix_to_mono;
use super::resample::{ResamplerConfig, StreamingResampler};

/// Facts about the source file (before conversion).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    /// Source sample rate in Hz.
    pub sample_rate: u32,
    /// Source channel count.
    pub channels: u16,
    /// Source bits per sample.
    pub bits_per_sample: u16,
    /// Source frame count (one frame = one sample per channel).
    pub frames: usize,
}

/// Read a WAV file to interleaved normalized `f32` (source rate/channels).
pub fn read_wav(path: &Path) -> Result<(Vec<f32>, WavInfo), AudioError> {
    let bytes = std::fs::read(path).map_err(|source| {
        AudioError::DeviceError(format!("cannot read {}: {source}", path.display()))
    })?;
    let (samples, info) = decode_wav(&bytes)
        .map_err(|reason| AudioError::UnsupportedFormat(format!("{}: {reason}", path.display())))?;
    Ok((samples, info))
}

/// Read a WAV file to mono `f32` at [`TARGET_SAMPLE_RATE`] — the engine's
/// input format.
pub fn read_wav_mono_16k(path: &Path) -> Result<(Vec<f32>, WavInfo), AudioError> {
    let (interleaved, info) = read_wav(path)?;
    let mono = to_mono_16k(&interleaved, &info);
    Ok((mono, info))
}

/// Downmix and resample decoded interleaved samples to mono 16 kHz.
pub fn to_mono_16k(interleaved: &[f32], info: &WavInfo) -> Vec<f32> {
    let channels = info.channels.max(1) as usize;
    let mut mono = vec![0.0f32; interleaved.len() / channels];
    if channels == 1 {
        mono.copy_from_slice(interleaved);
    } else {
        downmix_to_mono(interleaved, channels, &mut mono);
    }
    if info.sample_rate == TARGET_SAMPLE_RATE {
        return mono;
    }
    let mut resampler = StreamingResampler::new(ResamplerConfig {
        input_rate: info.sample_rate,
        output_rate: TARGET_SAMPLE_RATE,
        ..ResamplerConfig::default()
    })
    .expect("valid resampler config for a real source rate");
    let mut out = Vec::with_capacity(
        mono.len() * TARGET_SAMPLE_RATE as usize / info.sample_rate as usize + 64,
    );
    let mut scratch = vec![0.0f32; resampler.max_output_for(mono.len().min(8192)) + 8];
    for chunk in mono.chunks(8192) {
        let n = resampler.process_into(chunk, &mut scratch);
        out.extend_from_slice(&scratch[..n]);
    }
    loop {
        let n = resampler.finish_into(&mut scratch);
        if n == 0 {
            break;
        }
        out.extend_from_slice(&scratch[..n]);
    }
    out
}

/// Facts about a WAV file without keeping its samples.
pub fn read_wav_info(path: &Path) -> Result<WavInfo, AudioError> {
    read_wav(path).map(|(_, info)| info)
}

/// Encode mono `f32` samples (clamped to [-1, 1]) as a 16-bit PCM mono
/// RIFF/WAVE file in memory.
pub fn encode_wav_pcm16_mono(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &x in samples {
        let v = (x.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Write mono `f32` samples as a 16-bit PCM mono WAV file (via a
/// temporary file + rename, so a crash never leaves a half-written WAV
/// under the final name).
pub fn write_wav_pcm16_mono(path: &Path, samples: &[f32], sample_rate: u32) -> std::io::Result<()> {
    let tmp = path.with_extension("wav.part");
    std::fs::write(&tmp, encode_wav_pcm16_mono(samples, sample_rate))?;
    std::fs::rename(&tmp, path)
}

// --- container parsing -------------------------------------------------

fn fail<T>(reason: impl Into<String>) -> Result<T, AudioError> {
    Err(AudioError::UnsupportedFormat(reason.into()))
}

fn u16_at(b: &[u8], off: usize) -> Result<u16, AudioError> {
    let s = b
        .get(off..off + 2)
        .ok_or_else(|| AudioError::UnsupportedFormat("truncated WAV".into()))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], off: usize) -> Result<u32, AudioError> {
    let s = b
        .get(off..off + 4)
        .ok_or_else(|| AudioError::UnsupportedFormat("truncated WAV".into()))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn decode_wav(bytes: &[u8]) -> Result<(Vec<f32>, WavInfo), AudioError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return fail("not a RIFF/WAVE file");
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // (format, channels, rate, bits)
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32_at(bytes, pos + 4)? as usize;
        let start = pos + 8;
        let end = (start + size).min(bytes.len());
        let body = &bytes[start..end];
        match id {
            b"fmt " => {
                if body.len() < 16 {
                    return fail("truncated fmt chunk");
                }
                let mut format = u16_at(body, 0)?;
                let channels = u16_at(body, 2)?;
                let rate = u32_at(body, 4)?;
                let bits = u16_at(body, 14)?;
                if format == 0xFFFE {
                    // WAVE_FORMAT_EXTENSIBLE: real format is the first two
                    // bytes of the SubFormat GUID at offset 24.
                    if body.len() < 26 {
                        return fail("truncated extensible fmt chunk");
                    }
                    format = u16_at(body, 24)?;
                }
                fmt = Some((format, channels, rate, bits));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        pos = start + size + (size & 1); // chunks are word-aligned
    }
    let (format, channels, rate, bits) =
        fmt.ok_or_else(|| AudioError::UnsupportedFormat("WAV without fmt chunk".into()))?;
    let data =
        data.ok_or_else(|| AudioError::UnsupportedFormat("WAV without data chunk".into()))?;
    if channels == 0 || rate == 0 {
        return fail("WAV with zero channels or sample rate");
    }

    let bytes_per_sample = (bits / 8) as usize;
    if bytes_per_sample == 0 || bits % 8 != 0 {
        return fail(format!("unsupported bits per sample: {bits}"));
    }
    let frames = data.len() / (bytes_per_sample * channels as usize);
    let total = frames * channels as usize;
    let mut out = Vec::with_capacity(total);
    match (format, bits) {
        (1, 8) => push_int(data, total, &mut out, |v| v[0].to_f32_norm(), 1)?,
        (1, 16) => push_int(
            data,
            total,
            &mut out,
            |v| i16::from_le_bytes([v[0], v[1]]).to_f32_norm(),
            2,
        )?,
        (1, 32) => push_int(
            data,
            total,
            &mut out,
            |v| i32::from_le_bytes([v[0], v[1], v[2], v[3]]).to_f32_norm(),
            4,
        )?,
        (1, 24) => push_int(
            data,
            total,
            &mut out,
            |v| {
                let raw = i32::from_le_bytes([v[0], v[1], v[2], 0]) << 8 >> 8; // sign-extend
                i24_raw_to_f32(raw)
            },
            3,
        )?,
        (3, 24) => push_int(
            data,
            total,
            &mut out,
            |v| u24_raw_to_f32(u32::from_le_bytes([v[0], v[1], v[2], 0])),
            3,
        )?,
        (3, 32) => push_int(
            data,
            total,
            &mut out,
            |v| f32::from_le_bytes([v[0], v[1], v[2], v[3]]).to_f32_norm(),
            4,
        )?,
        (3, 64) => push_int(
            data,
            total,
            &mut out,
            |v| f64::from_le_bytes([v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]]).to_f32_norm(),
            8,
        )?,
        _ => {
            return fail(format!(
                "unsupported WAV encoding: format={format}, bits={bits}"
            ));
        }
    }
    Ok((
        out,
        WavInfo {
            sample_rate: rate,
            channels,
            bits_per_sample: bits,
            frames,
        },
    ))
}

/// Decode `total` little-endian samples of `size` bytes through `decode`.
fn push_int(
    data: &[u8],
    total: usize,
    out: &mut Vec<f32>,
    decode: impl Fn(&[u8]) -> f32,
    size: usize,
) -> Result<(), AudioError> {
    for i in 0..total {
        let s = data
            .get(i * size..(i + 1) * size)
            .ok_or_else(|| AudioError::UnsupportedFormat("truncated sample data".into()))?;
        out.push(decode(s));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_bytes(format: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&format.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * channels as u32 * (bits / 8) as u32).to_le_bytes());
        b.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(data);
        if data.len() % 2 == 1 {
            b.push(0);
        }
        b
    }

    fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sones-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn rejects_non_wav() {
        let p = tmp("x.wav", b"not a wav at all");
        assert!(read_wav(&p).is_err());
    }

    #[test]
    fn pcm16_mono_reads_normalized() {
        // 0, 16384 (0.5), -32768 (-1.0), 32767 (~<1.0)
        let mut data = Vec::new();
        for v in [0i16, 16384, -32768, 32767] {
            data.extend_from_slice(&v.to_le_bytes());
        }
        let p = tmp("pcm16.wav", &wav_bytes(1, 1, 16_000, 16, &data));
        let (samples, info) = read_wav(&p).unwrap();
        assert_eq!(info.frames, 4);
        assert_eq!(info.sample_rate, 16_000);
        assert_eq!(samples[0], 0.0);
        assert!((samples[1] - 0.5).abs() < 1e-4);
        assert!((samples[2] + 1.0).abs() < 1e-4);
        assert!(samples[3] > 0.99 && samples[3] <= 1.0);
    }

    #[test]
    fn stereo_downmixes_to_mono_at_16k() {
        // L=0.5, R=-0.5 → mono 0.0 at 48 kHz, must land as 16 kHz mono.
        let mut data = Vec::new();
        for _ in 0..480 {
            data.extend_from_slice(&16384i16.to_le_bytes());
            data.extend_from_slice(&(-16384i16).to_le_bytes());
        }
        let p = tmp("st.wav", &wav_bytes(1, 2, 48_000, 16, &data));
        let (mono, info) = read_wav_mono_16k(&p).unwrap();
        assert_eq!(info.channels, 2);
        assert!(
            (160.0 - mono.len() as f64).abs() <= 3.0,
            "len {}",
            mono.len()
        );
        for &s in &mono[12..mono.len().saturating_sub(12)] {
            assert!(s.abs() < 0.02, "{s}");
        }
    }

    #[test]
    fn float32_and_int24_read() {
        let mut data = Vec::new();
        for v in [0.25f32, -0.75f32] {
            data.extend_from_slice(&v.to_le_bytes());
        }
        let p = tmp("f32.wav", &wav_bytes(3, 1, 16_000, 32, &data));
        let (samples, _) = read_wav(&p).unwrap();
        assert!((samples[0] - 0.25).abs() < 1e-6);
        assert!((samples[1] + 0.75).abs() < 1e-6);

        // 24-bit PCM: 0x400000 = +0x400000<<8 in i24 raw = 0x40000000 → 0.5
        let mut d3 = Vec::new();
        d3.extend_from_slice(&[0x00, 0x00, 0x40]);
        d3.extend_from_slice(&[0x00, 0x00, 0xC0]); // negative
        let p = tmp("i24.wav", &wav_bytes(1, 1, 16_000, 24, &d3));
        let (samples, info) = read_wav(&p).unwrap();
        assert_eq!(info.bits_per_sample, 24);
        assert!((samples[0] - 0.5).abs() < 1e-3, "{}", samples[0]);
        assert!(samples[1] < -0.49, "{}", samples[1]);
    }

    #[test]
    fn extensible_format_is_understood() {
        // WAVE_FORMAT_EXTENSIBLE wrapper around PCM16 mono (fmt body is
        // 40 bytes: 16 base + 2 cbSize + 22 extension).
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&0xFFFEu16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&16_000u32.to_le_bytes());
        fmt.extend_from_slice(&(16_000u32 * 2).to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        fmt.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        fmt.extend_from_slice(&16u16.to_le_bytes()); // valid bits
        fmt.extend_from_slice(&3u32.to_le_bytes()); // channel mask
        // SubFormat GUID: first two bytes = PCM (1)
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&[0u8; 14]);

        let mut b = Vec::new();
        let data = 16384i16.to_le_bytes();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&((12 + 8 + fmt.len() + 8 + data.len()) as u32).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        b.extend_from_slice(&fmt);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);

        let p = tmp("ext.wav", &b);
        let (samples, _) = read_wav(&p).unwrap();
        assert!((samples[0] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn unknown_chunk_sizes_are_skipped() {
        // A LIST chunk before fmt must not break parsing.
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&100u32.to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"LIST");
        b.extend_from_slice(&5u32.to_le_bytes());
        b.extend_from_slice(b"INFOx"); // odd size → pad
        b.push(0);
        let fmt_data = wav_bytes(1, 1, 16_000, 16, &16384i16.to_le_bytes());
        b.extend_from_slice(&fmt_data[12..]);
        let p = tmp("list.wav", &b);
        let (samples, _) = read_wav(&p).unwrap();
        assert!((samples[0] - 0.5).abs() < 1e-4);
    }
}
