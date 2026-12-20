//! Offline TinyASR integration: real models + real speech, local files
//! only. **No network access happens in any of this code** — the crate
//! contains no HTTP client; models and audio are read from disk.
//!
//! Assets (all optional; tests skip with a message when absent):
//! * `models/en-fa.tzf`, `models/silero_vad.onnx`, `models/tinypar.tpar`
//!   — TinyASR runtime assets (provisioned at the pinned revision),
//! * `tests/data/jfk.wav` — public-domain English speech (16 kHz mono),
//! * `tests/data/lang/fa_medical.wav` — Persian speech with a medical
//!   term («متخصص», "specialist"; source repo unlicensed → not committed),
//! * `tests/data/lang/en_medical.wav` — English medical-terms recording
//!   (team-supplied; lane runs when present).

use std::path::{Path, PathBuf};
use std::time::Instant;

use sones::asr::tiny::AsrModels;
use sones::asr::transcript::Transcript;
use sones::asr::{AsrEngine, AsrEvent, EngineConfig};
use sones::audio::read_wav_mono_16k;

fn models_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models")
}

fn data(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(path)
}

fn have(path: &Path) -> bool {
    path.is_file()
}

/// Engine config against the real model assets; `language` spec as in
/// config ("auto", "en", "fa", "fa,en").
fn cfg(language: &str) -> EngineConfig {
    EngineConfig {
        language: language.into(),
        start_lang: String::new(),
        beam: 4,
        threads: 2,
        model: models_dir().join("en-fa.tzf"),
        vad: models_dir().join("silero_vad.onnx"),
        para: PathBuf::new(),
        low_cpu: false,
        decode_rtf: 0.1,
        biasing: sones::config::BiasingConfig::default(),
    }
}

fn models_or_skip() -> Option<AsrModels> {
    if !have(&cfg("").model) || !have(&cfg("").vad) {
        eprintln!("SKIP: models/en-fa.tzf + models/silero_vad.onnx not provisioned");
        return None;
    }
    Some(AsrModels::load(&cfg("auto")).expect("real models must load"))
}

struct Run {
    text: String,
    events: Vec<AsrEvent>,
    language: Option<String>,
}

fn transcribe(models: &AsrModels, cfg: &EngineConfig, samples: &[f32]) -> Run {
    let mut engine = models.new_session(cfg).expect("session");
    let mut events = Vec::new();
    let mut transcript = Transcript::new();
    for chunk in samples.chunks(8000) {
        let batch = engine.push(chunk).expect("push");
        transcript.extend(&batch);
        events.extend(batch);
    }
    let batch = engine.finish().expect("finish");
    transcript.extend(&batch);
    events.extend(batch);
    transcript.finish();
    Run {
        text: transcript.committed_text(),
        events,
        language: transcript.language().map(str::to_string),
    }
}

fn kinds(run: &Run) -> String {
    let (mut p, mut c, mut r, mut l, mut e) = (0, 0, 0, 0, 0);
    for ev in &run.events {
        match ev {
            AsrEvent::Partial { .. } => p += 1,
            AsrEvent::Committed(_) => c += 1,
            AsrEvent::Replaced(_) => r += 1,
            AsrEvent::Language(_) => l += 1,
            AsrEvent::EndOfTurn { .. } => e += 1,
        }
    }
    format!("partial={p} commit={c} replace={r} lang={l} eou={e}")
}

// --- model loading ----------------------------------------------------

#[test]
fn model_loads_and_exposes_verified_language_codes() {
    let Some(models) = models_or_skip() else {
        return;
    };
    // Codes come from the model file itself; the file name "en-fa" is not
    // evidence of anything. Verified list at the pinned revision:
    assert_eq!(models.languages(), ["en", "fa"]);
    assert!(models.chunk_ms() > 0);
}

#[test]
fn invalid_model_files_are_rejected_with_reasons() {
    let dir = std::env::temp_dir().join(format!("sones-asr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.tzf");
    std::fs::write(&bad, b"this is not a model").unwrap();
    let mut c = cfg("auto");
    c.model = bad.clone();
    let err = AsrModels::load(&c).unwrap_err();
    assert!(err.to_string().contains("suspiciously small"), "{err}");

    let mut big = b"TZF0".to_vec();
    big.resize(2 * 1024 * 1024, 0);
    std::fs::write(&bad, &big).unwrap();
    let err = AsrModels::load(&c).unwrap_err();
    assert!(err.to_string().contains("incompatible"), "{err}");

    // Truncated but plausibly typed: the engine itself rejects it. The
    // engine opens the real VAD graph first, so this case needs it.
    if have(&c.vad) {
        let mut trunc = b"TZF3".to_vec();
        trunc.resize(2 * 1024 * 1024, 0x2a);
        std::fs::write(&bad, &trunc).unwrap();
        let err = AsrModels::load(&c).unwrap_err();
        assert!(err.to_string().contains("invalid model"), "{err}");
    } else {
        eprintln!("SKIP (subcase): truncated-model rejection needs models/silero_vad.onnx");
    }

    // Compressed asset: explicit unpack hint.
    std::fs::write(&bad, [0x1fu8, 0x8b, 0x08, 0, 0, 0, 0, 0]).unwrap();
    let err = AsrModels::load(&c).unwrap_err();
    assert!(err.to_string().contains("gzip"), "{err}");

    // Missing VAD is reported with its path. The recognizer model must be
    // valid for the loader to reach the VAD check.
    let mut c2 = cfg("auto");
    if have(&c2.model) {
        c2.vad = dir.join("missing.onnx");
        let err = AsrModels::load(&c2).unwrap_err();
        assert!(err.to_string().contains("missing.onnx"), "{err}");
    } else {
        eprintln!("SKIP (subcase): missing-VAD reporting needs models/en-fa.tzf");
    }
}

// --- session lifecycle + streaming events + finalization --------------

#[test]
fn session_lifecycle_finish_and_reuse_of_loaded_models() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let silence = vec![0.0f32; 16_000];
    // Two sequential sessions from ONE loaded model set (models are
    // loaded once and kept in memory; sessions are per dictation).
    for _ in 0..2 {
        let mut engine = models.new_session(&cfg("auto")).expect("session");
        assert_eq!(engine.languages(), ["en", "fa"]);
        let _ = engine.push(&silence).expect("push");
        let _ = engine.finish().expect("finish");
        // Graceful finalization: no pushes or second finish after finish.
        assert!(matches!(
            engine.push(&silence),
            Err(sones::error::AsrError::BadState)
        ));
        assert!(matches!(
            engine.finish(),
            Err(sones::error::AsrError::BadState)
        ));
    }
}

#[test]
fn streaming_events_on_real_speech() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let Some(wav) = have(&data("jfk.wav")).then(|| data("jfk.wav")) else {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    };
    let (samples, _) = read_wav_mono_16k(&wav).expect("wav");
    let run = transcribe(&models, &cfg("auto"), &samples);
    eprintln!("jfk events: {}", kinds(&run));
    // Provisional vs committed: after finish only committed text remains,
    // and it is a real transcript of real speech (verified reference:
    // "And so my fellow Americans ask not what your country can do for
    // you. Ask what you can do for your country.").
    assert!(run.text.contains("country"), "{:?}", run.text);
    assert!(run.text.contains("ask not"), "{:?}", run.text);
    // Event cadence (how many partials/re-decodes) depends on CPU pacing,
    // build profile and host speed and is NOT deterministic — never
    // assert counts (verified: 25 events release vs 4 debug under load;
    // a slow runner can emit just the final Commit). What must hold:
    assert!(
        run.events
            .iter()
            .any(|e| matches!(e, AsrEvent::Committed(_))),
        "no commit events"
    );
    // Language reporting never lies: for English speech it is either
    // unset or "en" (the recognizer's own code).
    assert!(
        matches!(run.language.as_deref(), None | Some("en")),
        "wrong language reported: {:?}",
        run.language
    );
}

#[test]
fn replace_event_is_handled_when_tinypar_is_loaded() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let para = models_dir().join("tinypar.tpar");
    if !have(&para) {
        eprintln!("SKIP: models/tinypar.tpar not provisioned");
        return;
    }
    let Some(wav) = have(&data("jfk.wav")).then(|| data("jfk.wav")) else {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    };
    let mut c = cfg("auto");
    c.para = para;
    let (samples, _) = read_wav_mono_16k(&wav).expect("wav");
    let mut engine = models.new_session(&c).expect("session");
    let mut transcript = Transcript::new();
    for chunk in samples.chunks(8000) {
        transcript.extend(&engine.push(chunk).expect("push"));
    }
    let finals = engine.finish().expect("finish");
    let has_replace = finals.iter().any(|e| matches!(e, AsrEvent::Replaced(_)));
    eprintln!(
        "tinypar finish events: {} (replace: {has_replace})",
        finals.len()
    );
    transcript.extend(&finals);
    transcript.finish();
    assert!(transcript.committed_text().contains("country"));
    // The paragraph model rewrites the session at finish (documented
    // tinyasr behaviour). If the model declines to rewrite, the plain
    // committed text must still be intact — both paths keep committed
    // and provisional strictly separate.
    if has_replace {
        assert!(transcript.provisional_text().is_empty());
    }
}

#[test]
fn tinypar_loads_when_present_and_a_missing_file_is_skipped() {
    if models_or_skip().is_none() {
        return;
    }
    // Missing optional paragraph model: start-up continues (warned).
    let mut missing = cfg("fa");
    missing.para = models_dir().join("does-not-exist.tpar");
    AsrModels::load(&missing).expect("a missing tinypar file is not fatal");
    let para = models_dir().join("tinypar.tpar");
    if !have(&para) {
        eprintln!("SKIP: models/tinypar.tpar not provisioned");
        return;
    }
    // Present: loaded and bound (the default configuration path).
    let mut with_para = cfg("fa");
    with_para.para = para;
    let models = AsrModels::load(&with_para).expect("tinypar loads");
    let mut engine = models.new_session(&with_para).expect("session");
    engine.push(&vec![0.0f32; 16_000]).expect("push");
    engine.finish().expect("finish");
    // A corrupt file is still an error, never silently ignored.
    let bad = std::env::temp_dir().join(format!("sones-bad-{}.tpar", std::process::id()));
    std::fs::write(&bad, b"not a tinypar model").unwrap();
    let mut corrupt = cfg("fa");
    corrupt.para = bad.clone();
    assert!(AsrModels::load(&corrupt).is_err());
    let _ = std::fs::remove_file(bad);
}

// --- acceptance: offline transcription of a local recording -----------

#[test]
fn offline_execution_transcribes_local_recording_only() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let Some(wav) = have(&data("jfk.wav")).then(|| data("jfk.wav")) else {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    };
    // Everything below reads local files; the crate has no network code.
    let (samples, info) = read_wav_mono_16k(&wav).expect("wav");
    assert_eq!(info.sample_rate, 16_000);
    let run = transcribe(&models, &cfg("auto"), &samples);
    assert!(!run.text.is_empty());
    eprintln!("offline transcript: {:?}", run.text);
}

// --- memory + runtime measurements ------------------------------------

#[test]
fn memory_and_runtime_measurements() {
    fn rss_kb() -> Option<u64> {
        let s = std::fs::read_to_string("/proc/self/status").ok()?;
        s.lines()
            .find(|l| l.starts_with("VmRSS:"))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    }

    let before = rss_kb();
    let t0 = Instant::now();
    let Some(models) = models_or_skip() else {
        return;
    };
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;
    let after = rss_kb();

    let Some(wav) = have(&data("jfk.wav")).then(|| data("jfk.wav")) else {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    };
    let (samples, _) = read_wav_mono_16k(&wav).expect("wav");
    let seconds = samples.len() as f64 / 16_000.0;
    let t1 = Instant::now();
    let run = transcribe(&models, &cfg("auto"), &samples);
    let decode_s = t1.elapsed().as_secs_f64();

    let delta_mb = match (before, after) {
        (Some(b), Some(a)) => format!("{:.1} MB", (a as f64 - b as f64) / 1024.0),
        _ => "n/a (non-Linux host)".into(),
    };
    eprintln!(
        "measurements: model load {:.0} ms (RSS +{delta_mb}); audio {seconds:.2} s; \
         decode {decode_s:.2} s (RTF {:.2}); events {}; words {}",
        load_ms,
        decode_s / seconds,
        run.events.len(),
        run.text.split_whitespace().count()
    );
    assert!(
        load_ms < 60_000.0,
        "model load must stay reasonable: {load_ms}"
    );
    // Debug builds run far slower than release (unoptimized TinyASR
    // kernels) and shared CI runners add a lot of variance: GitHub's
    // Windows runners measured debug RTF 25.8-27 with no ASR code change
    // (2026-12-18), so the debug bound is a pathology check only (40x).
    // Optimized builds keep the strict 25x bound.
    let max_rtf = if cfg!(debug_assertions) { 40.0 } else { 25.0 };
    assert!(
        decode_s / seconds < max_rtf,
        "RTF too high: {} (limit {max_rtf})",
        decode_s / seconds
    );
}

// --- language lanes (tested separately) -------------------------------

#[test]
fn english_speech_lane() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let Some(wav) = have(&data("jfk.wav")).then(|| data("jfk.wav")) else {
        eprintln!("SKIP: tests/data/jfk.wav missing");
        return;
    };
    let (samples, _) = read_wav_mono_16k(&wav).expect("wav");
    let run = transcribe(&models, &cfg("en"), &samples);
    eprintln!("en lane: {:?}", run.text);
    assert!(run.text.contains("country"));
    assert!(
        !run.text
            .chars()
            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
    );
}

#[test]
fn persian_speech_lane() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let fa = data("lang/fa_medical.wav");
    if !have(&fa) {
        eprintln!(
            "SKIP: tests/data/lang/fa_medical.wav missing (unlicensed asset, provision locally)"
        );
        return;
    }
    let (samples, _) = read_wav_mono_16k(&fa).expect("wav");
    let run = transcribe(&models, &cfg("fa"), &samples);
    eprintln!("fa lane: {:?}", run.text);
    // Persian speech must produce Persian script.
    assert!(
        run.text
            .chars()
            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
        "no Persian script in {:?}",
        run.text
    );
}

#[test]
fn mixed_language_speech_lane() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let en = data("jfk.wav");
    let fa = data("lang/fa_medical.wav");
    if !have(&en) || !have(&fa) {
        eprintln!("SKIP: mixed lane needs tests/data/jfk.wav + tests/data/lang/fa_medical.wav");
        return;
    }
    let (mut samples, _) = read_wav_mono_16k(&en).expect("wav");
    let (fa_samples, _) = read_wav_mono_16k(&fa).expect("wav");
    samples.extend_from_slice(&fa_samples); // real speech of both languages
    let run = transcribe(&models, &cfg("fa,en"), &samples);
    eprintln!("mixed lane: {:?} ({})", run.text, kinds(&run));
    assert!(
        run.text.contains("country"),
        "english part lost: {:?}",
        run.text
    );
    assert!(
        run.text
            .chars()
            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
        "persian part lost: {:?}",
        run.text
    );
}

#[test]
fn english_medical_terms_lane() {
    let Some(models) = models_or_skip() else {
        return;
    };
    let wav = data("lang/en_medical.wav");
    if !have(&wav) {
        eprintln!("SKIP: tests/data/lang/en_medical.wav missing (team-supplied medical recording)");
        return;
    }
    let (samples, _) = read_wav_mono_16k(&wav).expect("wav");
    let run = transcribe(&models, &cfg("en"), &samples);
    eprintln!("en-medical lane: {:?}", run.text);
    assert!(!run.text.is_empty());
}
