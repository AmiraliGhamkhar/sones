//! End-to-end `sones eval run` over a tiny manifest built from the
//! committed synthetic recordings (benchmarks/fa_medical_synthetic/wav)
//! plus a generated digital-silence control. Needs the ASR models
//! (`models/`, provisioned in CI); skips with a message without them.

use std::path::{Path, PathBuf};

use sones::config::Config;
use sones::eval::Split;
use sones::eval::manifest::{ManifestRow, append_rows};
use sones::eval::record::relative_wav_path;
use sones::eval::runner::{RunOptions, run};
use sones::eval::split::speaker_split;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn speaker_in(split: Split) -> String {
    (1..=20)
        .map(|n| format!("S{n:02}"))
        .find(|s| speaker_split(s) == Some(split))
        .unwrap()
}

fn add(
    dir: &Path,
    rows: &mut Vec<ManifestRow>,
    speaker: &str,
    item: &str,
    kind: &str,
    split: Split,
    src: Option<&str>,
) {
    let rel = relative_wav_path(speaker, "quiet", "synthetic", item);
    let dest = dir.join(&rel);
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    match src {
        Some(wav) => {
            std::fs::copy(
                root().join("benchmarks/fa_medical_synthetic/wav").join(wav),
                &dest,
            )
            .unwrap();
        }
        None => {
            // 5 s of digital silence.
            sones::audio::wav::write_wav_pcm16_mono(&dest, &vec![0.0; 80_000], 16_000).unwrap();
        }
    }
    rows.push(ManifestRow {
        speaker: speaker.into(),
        role: "other".into(),
        device: "synthetic".into(),
        room: "quiet".into(),
        item_id: item.into(),
        kind: kind.into(),
        split,
        file: rel,
        duration_ms: 0,
        sample_rate: 16_000,
        recorded_unix: 1_800_000_000,
        script_version: "1".into(),
    });
}

#[test]
fn eval_run_scores_a_split_offline() {
    let config = Config::default();
    if !config.asr.model.is_file() || !config.asr.vad.is_file() {
        eprintln!("SKIP: models/en-fa.tzf + models/silero_vad.onnx not provisioned");
        return;
    }
    let dir = std::env::temp_dir().join(format!("sones-eval-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let dev = speaker_in(Split::Dev);
    let test = speaker_in(Split::Test);
    let mut rows = Vec::new();
    // Dev sentences whose script text equals a synthetic benchmark sentence.
    add(
        &dir,
        &mut rows,
        &dev,
        "vit_001",
        "sentence",
        Split::Dev,
        Some("bp_01_f.wav"),
    );
    add(
        &dir,
        &mut rows,
        &dev,
        "ctl_silence",
        "silence",
        Split::Dev,
        None,
    );
    add(
        &dir,
        &mut rows,
        &test,
        "neg_001",
        "sentence",
        Split::Test,
        Some("neg_fever_05_m.wav"),
    );
    let manifest = dir.join("manifest.csv");
    append_rows(&manifest, &rows).unwrap();

    let opts = RunOptions {
        manifest: manifest.clone(),
        split: Split::Dev,
        out_dir: None,
        release: None,
        allow_repeat: false,
    };
    let outcome = run(&config, &opts).expect("dev run");
    eprintln!("{}", outcome.summary);
    let json = std::fs::read_to_string(&outcome.json).unwrap();
    let md = std::fs::read_to_string(&outcome.markdown).unwrap();
    assert!(json.contains("\"split\": \"dev\""));
    assert!(json.contains("\"sentences\": 1"), "{json}");
    assert!(json.contains("\"non_speech_controls\": 1"));
    // Only dev rows were scored.
    assert!(!json.contains("neg_001"));
    // Digital silence must not produce words.
    assert!(json.contains("\"non_speech_words\": 0"), "{json}");
    // No transcript or reference text in either report.
    for out in [&json, &md] {
        assert!(!out.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)));
    }

    // The test split needs a release label, runs once per release.
    let mut test_opts = opts.clone();
    test_opts.split = Split::Test;
    assert!(run(&config, &test_opts).unwrap_err().contains("--release"));
    test_opts.release = Some("0.0.0-e2e".into());
    let first = run(&config, &test_opts).expect("first test run");
    assert!(
        first
            .json
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("eval-test-")
    );
    let again = run(&config, &test_opts).unwrap_err();
    assert!(again.contains("already reported"), "{again}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_split_guard_needs_a_release_and_runs_once() {
    use sones::eval::runner::guard_test_run;
    let dir = std::env::temp_dir().join(format!("sones-eval-guard-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(guard_test_run(&dir, None, false).is_err());
    assert!(guard_test_run(&dir, Some("bad release!"), false).is_err());
    let log = guard_test_run(&dir, Some("0.3.0"), false).unwrap();
    std::fs::write(
        &log,
        "run_unix,release,samples,asr_corrections_fingerprint,manifest_fingerprint,sones_version\n1800000000,0.3.0,10,x,y,0.3.0\n",
    )
    .unwrap();
    assert!(
        guard_test_run(&dir, Some("0.3.0"), false)
            .unwrap_err()
            .contains("already reported")
    );
    assert!(guard_test_run(&dir, Some("0.3.0"), true).is_ok());
    assert!(guard_test_run(&dir, Some("0.3.1"), false).is_ok());
    std::fs::remove_dir_all(&dir).ok();
}
