//! Decoder biasing on real models (v0.3.0): biasing toward the medical
//! lexicon must never create words on silence or noise.
//!
//! Runs only when `models/en-fa.tzf` + `models/silero_vad.onnx` are
//! provisioned (CI provisions them from the pinned tinyasr revision).
//!
//! Release builds only: each test decodes several seconds of audio with
//! beam 4 under three decoder configurations, which takes 15 s in a release
//! build but over 100 s per test in an unoptimized debug build (measured
//! 2026-12-20). In debug the tests are `#[ignore]`d, not weakened; CI runs
//! them with `cargo test --release --all-features --test asr_bias` right
//! after the release build, with every assertion unchanged.

use std::path::{Path, PathBuf};

use sones::asr::bias::{BiasParams, LexiconBias};
use sones::asr::tiny::AsrModels;
use sones::asr::transcript::Transcript;
use sones::asr::{AsrEngine, EngineConfig};
use sones::config::BiasingConfig;
use sones::processing::lexicon::Lexicon;

fn models_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models")
}

fn cfg(biasing: BiasingConfig) -> EngineConfig {
    EngineConfig {
        language: "fa".into(),
        start_lang: "fa".into(),
        beam: 4,
        threads: 2,
        model: models_dir().join("en-fa.tzf"),
        vad: models_dir().join("silero_vad.onnx"),
        para: PathBuf::new(),
        low_cpu: false,
        decode_rtf: 0.1,
        biasing,
    }
}

fn have_models() -> bool {
    let ok = Path::new(&models_dir().join("en-fa.tzf")).is_file()
        && Path::new(&models_dir().join("silero_vad.onnx")).is_file();
    if !ok {
        eprintln!("SKIP: models/en-fa.tzf + models/silero_vad.onnx not provisioned");
    }
    ok
}

fn transcribe(models: &AsrModels, c: &EngineConfig, samples: &[f32]) -> String {
    let mut engine = models.new_session(c).expect("session");
    let mut t = Transcript::new();
    for chunk in samples.chunks(8000) {
        t.extend(&engine.push(chunk).expect("push"));
    }
    t.extend(&engine.finish().expect("finish"));
    t.finish();
    t.committed_text()
}

/// Deterministic noise generator (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

/// Test signals, 16 kHz: silence, white noise, mains hum, clicks and a
/// voiced "babble" (harmonic stacks with drifting pitch and syllable-rate
/// amplitude) that the VAD treats as speech.
fn signals() -> Vec<(&'static str, Vec<f32>)> {
    let n = 16_000 * 4;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let silence = vec![0.0f32; n];
    let white: Vec<f32> = (0..n).map(|_| 0.08 * rng.next()).collect();
    let hum: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            (1..=5)
                .map(|h| 0.05 / h as f32 * (2.0 * std::f32::consts::PI * 50.0 * h as f32 * t).sin())
                .sum()
        })
        .collect();
    let clicks: Vec<f32> = (0..n)
        .map(|i| {
            if i % 4000 < 40 {
                0.5 * rng.next()
            } else {
                0.002 * rng.next()
            }
        })
        .collect();
    let babble: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            let f0 = 140.0 + 40.0 * (2.0 * std::f32::consts::PI * 0.7 * t).sin();
            let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).sin();
            let voiced: f32 = (1..=12)
                .map(|h| {
                    let f = f0 * h as f32;
                    let formant = (-((f - 700.0) / 500.0).powi(2)).exp()
                        + 0.6 * (-((f - 1600.0) / 600.0).powi(2)).exp();
                    formant * (2.0 * std::f32::consts::PI * f * t).sin()
                })
                .sum();
            0.08 * env * voiced + 0.01 * rng.next()
        })
        .collect();
    vec![
        ("silence", silence),
        ("white noise", white),
        ("mains hum", hum),
        ("clicks", clicks),
        ("voiced babble", babble),
    ]
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release-only: too slow unoptimized; CI runs it with --release"
)]
fn biasing_never_writes_lexicon_terms_on_silence_or_noise() {
    if !have_models() {
        return;
    }
    let lexicon = Lexicon::builtin().unwrap();
    let counter = LexiconBias::new(&lexicon, BiasParams::default());
    let off = BiasingConfig {
        enabled: false,
        ..BiasingConfig::default()
    };
    let shipped = BiasingConfig::default();
    // Far stronger than shipped and without the consensus guard: only the
    // acoustic gates stand between the lexicon and the noise.
    let aggressive = BiasingConfig {
        weight: 2.0,
        completion: 5.0,
        max_boost: 10.0,
        guard: false,
        ..BiasingConfig::default()
    };
    let m_off = AsrModels::load(&cfg(off.clone())).expect("models");
    let m_on = AsrModels::load(&cfg(shipped.clone())).expect("models");
    let m_hard = AsrModels::load(&cfg(aggressive.clone())).expect("models");
    assert_eq!(m_off.bias_phrases(), 0);
    assert!(m_on.bias_phrases() > 100);
    for (name, samples) in signals() {
        let plain = transcribe(&m_off, &cfg(off.clone()), &samples);
        let biased = transcribe(&m_on, &cfg(shipped.clone()), &samples);
        let hard = transcribe(&m_hard, &cfg(aggressive.clone()), &samples);
        eprintln!("{name}: plain={plain:?} shipped={biased:?} aggressive={hard:?}");
        if name == "silence" {
            assert!(plain.is_empty() && biased.is_empty() && hard.is_empty());
        }
        let base = counter.phrases_in(&plain);
        assert!(
            counter.phrases_in(&biased) <= base,
            "{name}: shipped biasing added a lexicon term: {plain:?} -> {biased:?}"
        );
        assert!(
            counter.phrases_in(&hard) <= base,
            "{name}: aggressive biasing added a lexicon term: {plain:?} -> {hard:?}"
        );
        // never more words than the unbiased decoder on non-speech
        let words = |t: &str| t.split_whitespace().count();
        assert!(
            words(&biased) <= words(&plain),
            "{name}: biasing added words: {plain:?} -> {biased:?}"
        );
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release-only: too slow unoptimized; CI runs it with --release"
)]
fn biasing_off_or_greedy_leaves_the_decoder_unchanged() {
    if !have_models() {
        return;
    }
    // beam 1 is never biased: identical text with biasing on and off
    let wav = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/jfk.wav");
    if !wav.is_file() {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    }
    let (samples, _) = sones::audio::read_wav_mono_16k(&wav).expect("wav");
    let mut on = cfg(BiasingConfig::default());
    on.beam = 1;
    on.language = "en".into();
    on.start_lang = "en".into();
    let mut off = on.clone();
    off.biasing.enabled = false;
    let m_on = AsrModels::load(&on).unwrap();
    let m_off = AsrModels::load(&off).unwrap();
    assert_eq!(
        m_on.bias_phrases(),
        0,
        "greedy decoding must not build a bias"
    );
    assert_eq!(
        transcribe(&m_on, &on, &samples),
        transcribe(&m_off, &off, &samples)
    );
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release-only: too slow unoptimized; CI runs it with --release"
)]
fn biasing_adds_no_lexicon_terms_to_foreign_speech_with_noise() {
    // Anti-context stress: English speech (tests/data/jfk.wav, no clinical
    // term) with white noise, decoded as Persian. Whatever the plain decoder writes, the shipped
    // biasing must not turn it into lexicon terms.
    if !have_models() {
        return;
    }
    let wav = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/jfk.wav");
    if !wav.is_file() {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    }
    let (speech, _) = sones::audio::read_wav_mono_16k(&wav).expect("wav");
    let lexicon = Lexicon::builtin().unwrap();
    let counter = LexiconBias::new(&lexicon, BiasParams::default());
    let off = BiasingConfig {
        enabled: false,
        ..BiasingConfig::default()
    };
    let on = BiasingConfig::default();
    let m_off = AsrModels::load(&cfg(off.clone())).expect("models");
    let m_on = AsrModels::load(&cfg(on.clone())).expect("models");
    let mut rng = Rng(7);
    let noisy: Vec<f32> = speech.iter().map(|s| s + 0.03 * rng.next()).collect();
    // (one variant only: CI runs this in a debug build)
    {
        let (name, samples) = ("speech+noise", &noisy);
        let plain = transcribe(&m_off, &cfg(off.clone()), samples);
        let biased = transcribe(&m_on, &cfg(on.clone()), samples);
        eprintln!("{name}:\n  plain  {plain:?}\n  biased {biased:?}");
        assert!(
            counter.phrases_in(&biased) <= counter.phrases_in(&plain),
            "{name}: biasing added a lexicon term: {plain:?} -> {biased:?}"
        );
    }
}
