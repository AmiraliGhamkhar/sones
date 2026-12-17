//! `sones eval record`: a console recording helper.
//!
//! Shows one prompt at a time, records it as 16 kHz mono 16-bit WAV through
//! the app's own capture chain (CPAL → WASAPI → mono → 16 kHz resampler)
//! and appends a row to `manifest.csv`. Files are saved **outside the
//! repository** (default `%USERPROFILE%\sones-eval\`); a folder inside a
//! Git working tree is refused unless explicitly allowed.
//!
//! A speaker reads only the sentences of their own split (see
//! [`super::split`]), in a per-speaker shuffled order, framed by the
//! negative controls: silence and room noise first, cough/keyboard and the
//! non-medical paragraph last. A session can be stopped and resumed: items
//! already in the manifest for the same speaker, room and microphone are
//! skipped.

use std::path::{Path, PathBuf};

use super::manifest::{KIND_SENTENCE, ManifestRow, read_manifest, valid_label};
use super::script::{ControlKind, Script};
use super::split::{Split, fnv1a64, speaker_split};

/// What to record in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    /// Sentences and controls.
    All,
    /// Script sentences only.
    Sentences,
    /// Negative controls only.
    Controls,
}

/// Options of `sones eval record`.
#[derive(Debug, Clone)]
pub struct RecordOptions {
    /// Speaker pseudonym (`S03`).
    pub speaker: String,
    /// Role category.
    pub role: String,
    /// Microphone label (`headset`, `laptop`).
    pub device: String,
    /// Room label (`quiet`, `ward`).
    pub room: String,
    /// Output folder (manifest + `wav/`).
    pub out_dir: PathBuf,
    /// Capture device name (`None` = config / system default).
    pub audio_device: Option<String>,
    /// What to record.
    pub only: Only,
    /// Allow an output folder inside a Git working tree.
    pub allow_inside_repo: bool,
}

/// One prompt of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    /// Sentence or control id.
    pub item_id: String,
    /// Manifest `kind` (`sentence` or the control kind).
    pub kind: String,
    /// Text to read (sentence text or the non-medical paragraph); empty
    /// for non-speech controls.
    pub prompt: String,
    /// Instruction line (controls).
    pub instruction: String,
    /// Fixed length in seconds; 0 = the operator stops the recording.
    pub duration_s: u32,
}

/// Default output folder: `%USERPROFILE%\sones-eval` on Windows,
/// `$HOME/sones-eval` elsewhere.
pub fn default_out_dir() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("sones-eval")
}

/// The Git working tree containing `path` (or its nearest existing
/// ancestor), if any.
pub fn enclosing_git_repo(path: &Path) -> Option<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut cur: Option<&Path> = Some(abs.as_path());
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

/// Validate the session labels (pseudonym, role, device, room).
pub fn validate_options(opts: &RecordOptions) -> Result<Split, String> {
    let split = speaker_split(&opts.speaker)
        .ok_or("--speaker must be a pseudonym like S01 (S + two or three digits); never a name")?;
    if !super::manifest::ROLES.contains(&opts.role.as_str()) {
        return Err(format!(
            "--role must be one of {:?}",
            super::manifest::ROLES
        ));
    }
    if !valid_label(&opts.device) || !valid_label(&opts.room) {
        return Err(
            "--device and --room are short labels: lowercase letters, digits and '-' (e.g. headset, laptop, quiet, ward)"
                .into(),
        );
    }
    if !opts.allow_inside_repo
        && let Some(repo) = enclosing_git_repo(&opts.out_dir)
    {
        return Err(format!(
            "{} is inside the Git working tree {}; recordings must stay out of the repository. \
             Choose another --out (default: %USERPROFILE%\\sones-eval).",
            opts.out_dir.display(),
            repo.display()
        ));
    }
    Ok(split)
}

/// Relative WAV path of an item: `wav/<speaker>/<speaker>_<room>_<device>_<item>.wav`.
pub fn relative_wav_path(speaker: &str, room: &str, device: &str, item_id: &str) -> String {
    format!("wav/{speaker}/{speaker}_{room}_{device}_{item_id}.wav")
}

/// The session's prompts, in recording order.
pub fn plan(script: &Script, speaker: &str, only: Only) -> Result<(Split, Vec<PlanItem>), String> {
    let split = speaker_split(speaker).ok_or("invalid speaker pseudonym")?;
    let control = |kind: ControlKind| -> Vec<PlanItem> {
        script
            .controls
            .iter()
            .filter(|c| c.kind == kind)
            .map(|c| PlanItem {
                item_id: c.id.clone(),
                kind: c.kind.as_str().to_string(),
                prompt: c.reference.clone(),
                instruction: c.instruction.clone(),
                duration_s: c.duration_s,
            })
            .collect()
    };
    let mut sentences: Vec<_> = script.sentences_in(split).collect();
    sentences.sort_by_key(|s| {
        (
            fnv1a64(format!("order|{speaker}|{}", s.id).as_bytes()),
            s.id.clone(),
        )
    });
    let sentence_items = sentences.into_iter().map(|s| PlanItem {
        item_id: s.id.clone(),
        kind: KIND_SENTENCE.to_string(),
        prompt: s.text.clone(),
        instruction: String::new(),
        duration_s: 0,
    });
    let mut items = Vec::new();
    if only != Only::Sentences {
        items.extend(control(ControlKind::Silence));
        items.extend(control(ControlKind::RoomNoise));
    }
    if only != Only::Controls {
        items.extend(sentence_items);
    }
    if only != Only::Sentences {
        items.extend(control(ControlKind::CoughKeyboard));
        items.extend(control(ControlKind::NonmedicalSpeech));
    }
    Ok((split, items))
}

/// Items of `plan` not yet in the manifest for this speaker/room/device.
pub fn remaining<'a>(
    plan: &'a [PlanItem],
    existing: &[ManifestRow],
    opts: &RecordOptions,
) -> Vec<&'a PlanItem> {
    plan.iter()
        .filter(|p| {
            !existing.iter().any(|r| {
                r.speaker == opts.speaker
                    && r.room == opts.room
                    && r.device == opts.device
                    && r.item_id == p.item_id
            })
        })
        .collect()
}

/// Peak amplitude and RMS level (dBFS) of a clip.
pub fn levels(samples: &[f32]) -> (f32, f32) {
    let peak = samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let rms = if samples.is_empty() {
        0.0
    } else {
        (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
    };
    let db = if rms > 0.0 {
        20.0 * rms.log10()
    } else {
        -120.0
    };
    (peak, db)
}

/// A printable prompt sheet (HTML, right-to-left) for a speaker, in
/// recording order, so the speaker can read from paper or a second screen
/// while the operator drives the console.
pub fn sheet_html(script: &Script, speaker: &str) -> Result<String, String> {
    let (split, items) = plan(script, speaker, Only::All)?;
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut html = String::new();
    html.push_str("<!doctype html>\n<html lang=\"fa\" dir=\"rtl\"><head><meta charset=\"utf-8\">");
    html.push_str(&format!(
        "<title>sones eval — {}</title><style>body{{font-family:Tahoma,Vazirmatn,sans-serif;font-size:20px;line-height:1.9;margin:2em}}li{{margin:.6em 0}}code{{direction:ltr;unicode-bidi:embed;font-size:14px;color:#555}}.c{{color:#7a4b00}}</style></head><body>\n",
        esc(speaker)
    ));
    html.push_str(&format!(
        "<h1>برگهٔ خواندن — گوینده {} ({})</h1>\n<p>همهٔ جمله‌ها ساختگی‌اند و به هیچ بیمار واقعی مربوط نیستند. هر جمله را یک بار با سرعت عادی، همان‌طور که در پرونده دیکته می‌کنید، بخوانید. اعداد را طبیعی بخوانید.</p>\n<ol>\n",
        esc(speaker),
        split
    ));
    for item in &items {
        if item.kind == KIND_SENTENCE {
            html.push_str(&format!(
                "<li>{} <code>{}</code></li>\n",
                esc(&item.prompt),
                esc(&item.item_id)
            ));
        } else {
            let body = if item.prompt.is_empty() {
                String::new()
            } else {
                format!("<br>{}", esc(&item.prompt))
            };
            html.push_str(&format!(
                "<li class=\"c\">[{}] {}{} <code>{}</code></li>\n",
                esc(&item.kind),
                esc(&item.instruction),
                body,
                esc(&item.item_id)
            ));
        }
    }
    html.push_str("</ol>\n</body></html>\n");
    Ok(html)
}

/// Load the manifest rows already in `out_dir` (empty when none).
pub fn existing_rows(out_dir: &Path) -> Result<Vec<ManifestRow>, String> {
    let path = out_dir.join("manifest.csv");
    if path.is_file() {
        read_manifest(&path)
    } else {
        Ok(Vec::new())
    }
}

/// Run the interactive session (needs a build with the `cpal` feature).
#[cfg(feature = "cpal")]
pub fn run(opts: &RecordOptions, config: &crate::config::Config) -> Result<(), String> {
    interactive::run(opts, config)
}

/// Run the interactive session (needs a build with the `cpal` feature).
#[cfg(not(feature = "cpal"))]
pub fn run(_opts: &RecordOptions, _config: &crate::config::Config) -> Result<(), String> {
    Err("recording needs a build with microphone support (--features cpal); the release sones.exe has it".into())
}

#[cfg(feature = "cpal")]
mod interactive {
    use std::io::{BufRead, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::audio::cpal_host::CpalHost;
    use crate::audio::{CaptureConfig, DeviceSelector, ShutdownPolicy, start_capture};
    use crate::eval::manifest::append_rows;
    use crate::eval::script::SCRIPT_VERSION;

    /// Longest clip the operator can record before it stops by itself.
    const MAX_MANUAL_S: u64 = 120;

    fn read_line() -> String {
        let mut s = String::new();
        let _ = std::io::stdin().lock().read_line(&mut s);
        s.trim().to_lowercase()
    }

    fn record_clip(
        host: &CpalHost,
        capture: &CaptureConfig,
        fixed_s: u32,
    ) -> Result<Vec<f32>, String> {
        let session =
            start_capture(host, capture).map_err(|e| format!("cannot open the microphone: {e}"))?;
        let queue = Arc::clone(session.queue());
        let stop = Arc::new(AtomicBool::new(false));
        if fixed_s == 0 {
            let flag = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = std::io::stdin().lock().read_line(&mut s);
                flag.store(true, Ordering::SeqCst);
            });
            println!("  ● recording… press Enter to stop");
        } else {
            println!("  ● recording {fixed_s} s…");
        }
        let started = Instant::now();
        let limit = if fixed_s == 0 {
            Duration::from_secs(MAX_MANUAL_S)
        } else {
            Duration::from_secs(u64::from(fixed_s))
        };
        let mut samples = Vec::new();
        let mut last_tick = 0u64;
        while !stop.load(Ordering::SeqCst) && started.elapsed() < limit {
            queue.drain_into(&mut samples);
            if let Some(err) = session.poll_error() {
                let _ = session.stop();
                return Err(format!("microphone error: {err}"));
            }
            let secs = started.elapsed().as_secs();
            if fixed_s > 0 && secs != last_tick && secs.is_multiple_of(10) {
                print!("  {}s ", u64::from(fixed_s).saturating_sub(secs));
                let _ = std::io::stdout().flush();
                last_tick = secs;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        if fixed_s == 0 && !stop.load(Ordering::SeqCst) {
            println!("  (stopped automatically after {MAX_MANUAL_S} s; press Enter to continue)");
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let report = session
            .stop()
            .map_err(|e| format!("cannot stop the microphone: {e}"))?;
        queue.drain_into(&mut samples);
        if report.stats.dropped_frames > 0 {
            println!(
                "  ! {} audio frames were dropped (computer too busy); please redo this item",
                report.stats.dropped_frames
            );
        }
        if fixed_s > 0 {
            println!();
        }
        Ok(samples)
    }

    pub(super) fn run(opts: &RecordOptions, config: &crate::config::Config) -> Result<(), String> {
        let split = validate_options(opts)?;
        let script = Script::embedded()?;
        let (_, plan) = plan(&script, &opts.speaker, opts.only)?;
        std::fs::create_dir_all(opts.out_dir.join("wav").join(&opts.speaker))
            .map_err(|e| format!("cannot create {}: {e}", opts.out_dir.display()))?;
        let manifest = opts.out_dir.join("manifest.csv");
        let existing = existing_rows(&opts.out_dir)?;
        if let Some(r) = existing
            .iter()
            .find(|r| r.speaker == opts.speaker && r.role != opts.role)
        {
            return Err(format!(
                "speaker {} is already recorded with role {}; use the same role (or another code)",
                opts.speaker, r.role
            ));
        }
        let todo = remaining(&plan, &existing, opts);

        let mut capture = CaptureConfig::from_audio(&config.audio);
        capture.shutdown = ShutdownPolicy::Drain;
        capture.queue_capacity_frames = capture.queue_capacity_frames.max(16_000 * 10);
        if let Some(name) = &opts.audio_device {
            capture.selector = DeviceSelector::from_config(name);
        }
        let host = CpalHost::new();

        println!(
            "sones eval record — speaker {} ({}), split {split}, room {}, microphone {}",
            opts.speaker, opts.role, opts.room, opts.device
        );
        println!("output: {}", opts.out_dir.display());
        println!(
            "{} of {} items left. Keys: Enter = record, s = skip, q = quit (resume later with the same command).\n",
            todo.len(),
            plan.len()
        );
        let total = todo.len();
        for (i, item) in todo.into_iter().enumerate() {
            loop {
                println!("[{}/{}] {}", i + 1, total, item.item_id);
                if !item.instruction.is_empty() {
                    println!("  {}", item.instruction);
                }
                if !item.prompt.is_empty() {
                    println!("\n    {}\n", item.prompt);
                }
                print!("  Enter = record, s = skip, q = quit > ");
                let _ = std::io::stdout().flush();
                match read_line().as_str() {
                    "q" => {
                        println!("stopped; run the same command to continue.");
                        return Ok(());
                    }
                    "s" => break,
                    _ => {}
                }
                let samples = record_clip(&host, &capture, item.duration_s)?;
                let seconds = samples.len() as f64 / 16_000.0;
                let (peak, rms_db) = levels(&samples);
                println!(
                    "  {seconds:.1} s, peak {:.0}%, level {rms_db:.0} dBFS",
                    peak * 100.0
                );
                let speech = item.kind == KIND_SENTENCE
                    || item.kind == ControlKind::NonmedicalSpeech.as_str();
                if peak >= 0.99 {
                    println!(
                        "  ! clipping: move the microphone away or lower the input gain, then redo"
                    );
                }
                if speech && (seconds < 0.8 || rms_db < -55.0) {
                    println!("  ! very short or very quiet: check the microphone, then redo");
                }
                print!("  Enter = keep, r = redo > ");
                let _ = std::io::stdout().flush();
                if read_line() == "r" {
                    continue;
                }
                let rel = relative_wav_path(&opts.speaker, &opts.room, &opts.device, &item.item_id);
                let row = ManifestRow {
                    speaker: opts.speaker.clone(),
                    role: opts.role.clone(),
                    device: opts.device.clone(),
                    room: opts.room.clone(),
                    item_id: item.item_id.clone(),
                    kind: item.kind.clone(),
                    split,
                    file: rel.clone(),
                    duration_ms: (seconds * 1000.0).round() as u64,
                    sample_rate: 16_000,
                    recorded_unix: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                    script_version: SCRIPT_VERSION.to_string(),
                };
                crate::audio::wav::write_wav_pcm16_mono(
                    &row.wav_path(&opts.out_dir),
                    &samples,
                    16_000,
                )
                .map_err(|e| format!("cannot save {rel}: {e}"))?;
                append_rows(&manifest, &[row])
                    .map_err(|e| format!("cannot update {}: {e}", manifest.display()))?;
                println!("  saved {rel}\n");
                break;
            }
        }
        println!(
            "session complete. Check it with: sones eval check --manifest {}",
            manifest.display()
        );
        Ok(())
    }
}
