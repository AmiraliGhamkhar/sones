//! `sones eval run`: the full offline pipeline over one split.
//!
//! For every manifest row of the requested split: read the WAV, stream it
//! through the same TinyASR session the app uses, run the deterministic
//! text pipeline configured exactly like the app, and score the result
//! against the script ([`super::metrics`]). The pipeline is also run on the
//! verbatim reference, which gives the "perfect transcript" text the final
//! WER is measured against and the term-recall ceiling.
//!
//! The held-out test split is guarded: it needs a release label and is
//! logged in `test-runs.csv` next to the manifest; a second test run for the
//! same release is refused unless explicitly allowed.

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::asr::tiny::AsrModels;
use crate::asr::transcript::Transcript;
use crate::asr::{AsrEvent, EngineConfig};
use crate::config::Config;
use crate::processing::{NormalizeOptions, Pipeline};
use crate::session::Session;

use super::manifest::{KIND_SENTENCE, ManifestRow, check_files, check_rows, read_manifest};
use super::metrics::{Lexicon, SampleKind, ScoreInput, score};
use super::report::{Gate, Report, RunInfo, SampleResult};
use super::script::{ControlKind, SCRIPT_VERSION, Script};
use super::split::{Split, fnv1a64};

/// Options of one evaluation run.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Manifest CSV (recordings are resolved relative to its folder).
    pub manifest: PathBuf,
    /// Split to evaluate.
    pub split: Split,
    /// Report folder (default: `reports/` next to the manifest).
    pub out_dir: Option<PathBuf>,
    /// Release label; required for the test split.
    pub release: Option<String>,
    /// Allow a second test-split run for the same release.
    pub allow_repeat: bool,
}

/// Result of a run.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// Markdown report.
    pub markdown: PathBuf,
    /// JSON report.
    pub json: PathBuf,
    /// Hallucination gate.
    pub gate: Gate,
    /// One-line summary (numbers only).
    pub summary: String,
}

/// One streamed transcription (text stays in memory; never logged).
#[derive(Debug, Clone)]
pub struct Transcription {
    /// Committed recognizer text.
    pub raw: String,
    /// Audio length in seconds.
    pub audio_s: f64,
    /// Wall time of the whole decode in ms.
    pub decode_ms: f64,
    /// Finalization (end of audio → final) in ms.
    pub finalize_ms: f64,
    /// Time to the first partial in ms.
    pub first_partial_ms: Option<f64>,
}

/// Stream 16 kHz mono samples through a fresh session, like
/// `sones --transcribe` and the live app.
pub fn transcribe_samples(
    models: &AsrModels,
    engine_cfg: &EngineConfig,
    samples: &[f32],
) -> Result<Transcription, String> {
    let engine = models
        .new_session(engine_cfg)
        .map_err(|e| format!("cannot open ASR session: {e}"))?;
    let mut session = Session::new(Box::new(engine));
    let mut transcript = Transcript::new();
    session
        .start()
        .map_err(|e| format!("session did not start: {e}"))?;
    let t0 = Instant::now();
    let mut first_partial_ms = None;
    for frame in samples.chunks(8000) {
        let batch = session
            .push(frame)
            .map_err(|e| format!("ASR push failed: {e}"))?;
        if first_partial_ms.is_none() && batch.iter().any(|e| matches!(e, AsrEvent::Partial { .. }))
        {
            first_partial_ms = Some(t0.elapsed().as_secs_f64() * 1e3);
        }
        transcript.extend(batch);
    }
    let t1 = Instant::now();
    let batch = session
        .finalize()
        .map_err(|e| format!("ASR finalize failed: {e}"))?;
    transcript.extend(batch);
    let finalize_ms = t1.elapsed().as_secs_f64() * 1e3;
    transcript.finish();
    Ok(Transcription {
        raw: transcript.committed_text(),
        audio_s: samples.len() as f64 / 16_000.0,
        decode_ms: t0.elapsed().as_secs_f64() * 1e3,
        finalize_ms,
        first_partial_ms,
    })
}

/// Fingerprint (FNV-1a 64, hex) of text with line endings normalized.
pub fn text_fingerprint(text: &str) -> String {
    format!("{:016x}", fnv1a64(text.replace('\r', "").as_bytes()))
}

/// Fingerprint of the shipped `data/asr_corrections.toml`.
pub fn corrections_fingerprint() -> String {
    text_fingerprint(crate::processing::ASR_CORRECTIONS_TOML)
}

/// The text pipeline exactly as the app builds it from `config`.
pub fn app_pipeline(config: &Config) -> Result<Pipeline, String> {
    Pipeline::new(
        NormalizeOptions {
            digits: config.processing.digit_style(),
        },
        config.processing.enable_context_dependent_terms,
    )
    .map(|p| p.with_remove_fillers(config.processing.remove_fillers))
    .map_err(|e| format!("text pipeline: {e}"))
}

/// Engine settings with relative model paths resolved beside the
/// executable when missing in the working directory (as the app does).
pub fn engine_config(config: &Config) -> EngineConfig {
    let mut cfg = EngineConfig::from_config(config);
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        for path in [&mut cfg.model, &mut cfg.vad, &mut cfg.para] {
            *path = crate::config::resolve_beside(path, &exe_dir);
        }
    }
    cfg
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Release labels: `[A-Za-z0-9._-]`, 1–40 characters.
pub fn valid_release(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 40
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

const TEST_LOG_HEADER: &str =
    "run_unix,release,samples,asr_corrections_fingerprint,manifest_fingerprint,sones_version";

/// Check the once-per-release rule for the test split. Returns the log
/// path to append to after a successful run.
pub fn guard_test_run(
    manifest_dir: &Path,
    release: Option<&str>,
    allow_repeat: bool,
) -> Result<PathBuf, String> {
    let release = release.ok_or(
        "the test split needs --release <version>: it is reported once per release and never used for tuning",
    )?;
    if !valid_release(release) {
        return Err("--release: use letters, digits, '.', '_' or '-' (e.g. 0.3.0)".into());
    }
    let log = manifest_dir.join("test-runs.csv");
    if let Ok(text) = std::fs::read_to_string(&log) {
        let already = text
            .lines()
            .skip(1)
            .any(|l| l.split(',').nth(1) == Some(release));
        if already && !allow_repeat {
            return Err(format!(
                "the test split was already reported for release {release} (see {}). \
                 The test set is reported once per release; tune on dev only. \
                 Use --allow-repeat only to re-run an identical build after a failed run.",
                log.display()
            ));
        }
    }
    Ok(log)
}

fn sample_kind(row: &ManifestRow, script: &Script) -> Option<SampleKind> {
    if row.kind == KIND_SENTENCE {
        let s = script.sentence(&row.item_id)?;
        Some(if s.category == "general" {
            SampleKind::GeneralSentence
        } else {
            SampleKind::Sentence
        })
    } else {
        let c = script.control(&row.item_id)?;
        Some(if c.kind == ControlKind::NonmedicalSpeech {
            SampleKind::NonmedicalControl
        } else {
            SampleKind::NonSpeechControl
        })
    }
}

/// Run the evaluation. Progress goes to stderr as sample ids only.
pub fn run(config: &Config, opts: &RunOptions) -> Result<RunOutcome, String> {
    let script = Script::embedded()?;
    let lexicon = Lexicon::embedded();
    let manifest_text = std::fs::read_to_string(&opts.manifest)
        .map_err(|e| format!("cannot read manifest {}: {e}", opts.manifest.display()))?;
    let rows = read_manifest(&opts.manifest)?;
    let manifest_dir = opts
        .manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    let problems = check_rows(&rows, &script);
    if !problems.is_empty() {
        return Err(format!(
            "manifest check failed ({} problems; run `sones eval check`):\n  {}",
            problems.len(),
            problems
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n  ")
        ));
    }
    let selected: Vec<&ManifestRow> = rows.iter().filter(|r| r.split == opts.split).collect();
    if selected.is_empty() {
        return Err(format!("no {} recordings in the manifest", opts.split));
    }
    let owned: Vec<ManifestRow> = selected.iter().map(|r| (*r).clone()).collect();
    let file_problems = check_files(&owned, &manifest_dir);
    if !file_problems.is_empty() {
        return Err(format!(
            "recording check failed:\n  {}",
            file_problems
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n  ")
        ));
    }
    let test_log = if opts.split == Split::Test {
        Some(guard_test_run(
            &manifest_dir,
            opts.release.as_deref(),
            opts.allow_repeat,
        )?)
    } else {
        None
    };

    let engine_cfg = engine_config(config);
    let t0 = Instant::now();
    let models = AsrModels::load(&engine_cfg).map_err(|e| format!("cannot load models: {e}"))?;
    let model_load_ms = t0.elapsed().as_secs_f64() * 1e3;
    let pipeline = app_pipeline(config)?;
    let process = |text: &str| -> (String, f64) {
        let t = Instant::now();
        let out = if config.processing.enabled {
            pipeline.process(text).text
        } else {
            text.to_string()
        };
        (out, t.elapsed().as_secs_f64() * 1e3)
    };

    let mut results = Vec::with_capacity(selected.len());
    for (i, row) in selected.iter().enumerate() {
        let id = row.sample_id();
        eprintln!("[{}/{}] {id}", i + 1, selected.len());
        let kind = sample_kind(row, &script).ok_or_else(|| format!("{id}: unknown item"))?;
        let (samples, _info) = crate::audio::read_wav_mono_16k(&row.wav_path(&manifest_dir))
            .map_err(|e| format!("{id}: {e}"))?;
        let tr =
            transcribe_samples(&models, &engine_cfg, &samples).map_err(|e| format!("{id}: {e}"))?;
        let (hyp_final, pipeline_ms) = process(&tr.raw);

        let empty: Vec<String> = Vec::new();
        let (reference, terms, negations, is_dose, category) = if row.kind == KIND_SENTENCE {
            let s = script.sentence(&row.item_id).expect("checked");
            (
                s.text.as_str(),
                &s.terms,
                &s.negations,
                s.has_tag("dose"),
                s.category.clone(),
            )
        } else {
            let c = script.control(&row.item_id).expect("checked");
            (
                c.reference.as_str(),
                &empty,
                &empty,
                false,
                c.kind.as_str().to_string(),
            )
        };
        let (reference_final, _) = process(reference);
        let sc = score(
            &ScoreInput {
                kind,
                reference,
                reference_final: &reference_final,
                hyp_raw: &tr.raw,
                hyp_final: &hyp_final,
                expected_terms: terms,
                negations,
                is_dose,
            },
            &lexicon,
        );
        results.push(SampleResult {
            id,
            speaker: row.speaker.clone(),
            role: row.role.clone(),
            device: row.device.clone(),
            room: row.room.clone(),
            category,
            kind,
            score: sc,
            audio_s: tr.audio_s,
            decode_ms: tr.decode_ms,
            finalize_ms: tr.finalize_ms,
            first_partial_ms: tr.first_partial_ms,
            pipeline_ms,
        });
    }

    let build = crate::diagnostics::build_info();
    let run_unix = now_unix();
    let info = RunInfo {
        split: Some(opts.split),
        release: opts.release.clone().unwrap_or_default(),
        version: build.version.to_string(),
        commit: build.commit.to_string(),
        settings: vec![
            ("app.language".into(), config.app.language.clone()),
            ("asr.profile".into(), config.asr.profile.clone()),
            ("asr.beam".into(), engine_cfg.beam.to_string()),
            ("asr.threads".into(), engine_cfg.threads.to_string()),
            ("asr.low_cpu".into(), engine_cfg.low_cpu.to_string()),
            (
                "asr.tinypar".into(),
                (!engine_cfg.para.as_os_str().is_empty() && engine_cfg.para.exists()).to_string(),
            ),
            (
                "processing.enabled".into(),
                config.processing.enabled.to_string(),
            ),
            (
                "processing.remove_fillers".into(),
                config.processing.remove_fillers.to_string(),
            ),
            (
                "processing.enable_context_dependent_terms".into(),
                config.processing.enable_context_dependent_terms.to_string(),
            ),
        ],
        script_version: SCRIPT_VERSION.to_string(),
        corrections_fingerprint: corrections_fingerprint(),
        manifest_fingerprint: text_fingerprint(&manifest_text),
        run_unix,
        model_load_ms,
    };
    let report = Report { info, results };

    let out_dir = opts
        .out_dir
        .clone()
        .unwrap_or_else(|| manifest_dir.join("reports"));
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let stem = format!("eval-{}-{run_unix}", opts.split);
    let json = out_dir.join(format!("{stem}.json"));
    let markdown = out_dir.join(format!("{stem}.md"));
    std::fs::write(&json, report.to_json())
        .map_err(|e| format!("cannot write {}: {e}", json.display()))?;
    std::fs::write(&markdown, report.to_markdown())
        .map_err(|e| format!("cannot write {}: {e}", markdown.display()))?;

    if let Some(log) = test_log {
        use std::io::Write;
        let new = !log.is_file();
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| format!("cannot write {}: {e}", log.display()))?;
        let mut line = String::new();
        if new {
            line.push_str(TEST_LOG_HEADER);
            line.push('\n');
        }
        line.push_str(&format!(
            "{run_unix},{},{},{},{},{}\n",
            report.info.release,
            report.results.len(),
            report.info.corrections_fingerprint,
            report.info.manifest_fingerprint,
            report.info.version
        ));
        f.write_all(line.as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", log.display()))?;
    }

    let o = report.overall();
    let pct = |v: Option<f64>| {
        v.map(|x| format!("{:.1}%", x * 100.0))
            .unwrap_or_else(|| "n/a".into())
    };
    let summary = format!(
        "{} split: {} samples; WER {}; term recall {}; precision {}; numbers exact {}; doses exact {}; negations kept {}; hallucinations {} words / {} terms (gate {})",
        opts.split,
        report.results.len(),
        pct(o.wer()),
        pct(o.term_recall()),
        pct(o.term_precision()),
        pct(o.number_exact_rate()),
        pct(o.dose_exact_rate()),
        pct(o.negation_preservation()),
        report.hallucinated_words(),
        report.hallucinated_terms(),
        report.gate().as_str()
    );
    Ok(RunOutcome {
        markdown,
        json,
        gate: report.gate(),
        summary,
    })
}
