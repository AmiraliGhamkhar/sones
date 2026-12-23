//! Command-line front end shared by both executables.
//!
//! * `sones.exe` — the desktop app. Release builds use the Windows GUI
//!   subsystem: double-clicking it opens no console window. Logs go to a
//!   text-free log file ([`crate::diagnostics::log_file_path`]) and a fatal
//!   start-up error is shown in a message box. Command-line options still
//!   work (best effort: it attaches to the parent console).
//! * `sones-cli.exe` — the same commands in a console executable, for
//!   tests, diagnostics, benchmarks and scripts (`--version`,
//!   `--transcribe`, `--devices`, `eval`, …). Without arguments it runs the
//!   desktop app with its log on the console.
//!
//! Startup: load configuration → initialize logging → run the app loop.

use std::process::ExitCode;

use crate::app;
use crate::config::Config;
use crate::diagnostics;
use crate::ui::NullUi;

/// Which executable is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    /// `sones.exe`: no console window (release builds); log to a file.
    Desktop,
    /// `sones-cli.exe`: console executable; log to stderr.
    Console,
}

/// Entry point of both executables.
pub fn main(frontend: Frontend) -> ExitCode {
    if frontend == Frontend::Desktop && std::env::args().nth(1).is_some() {
        // A command-line option given to the windowed executable: print to
        // the console it was started from, if any (use sones-cli.exe for
        // scripts: a shell does not wait for a windowed executable).
        crate::windows::attach_parent_console();
    }
    match std::env::args().nth(1).as_deref() {
        Some("--licenses") => {
            print!("{}", crate::license::report());
            return ExitCode::SUCCESS;
        }
        Some("--version") => {
            let info = diagnostics::build_info();
            println!(
                "sones {} ({} {}, {})",
                info.version, info.target, info.profile, info.commit
            );
            return ExitCode::SUCCESS;
        }
        Some("--transcribe") => {
            let path = match std::env::args().nth(2) {
                Some(p) => p,
                None => {
                    eprintln!("usage: sones --transcribe <file.wav> [--json]");
                    return ExitCode::from(2);
                }
            };
            let json = match std::env::args().nth(3).as_deref() {
                None => false,
                Some("--json") => true,
                Some(other) => {
                    eprintln!(
                        "unknown argument: {other} (usage: sones --transcribe <file.wav> [--json])"
                    );
                    return ExitCode::from(2);
                }
            };
            return transcribe(&path, json);
        }
        Some("--devices") => {
            list_devices();
            return ExitCode::SUCCESS;
        }
        Some("--injection-lab") => {
            // Interactive Windows injection lab (synthetic text only).
            #[cfg(windows)]
            {
                return ExitCode::from(crate::injection::lab::run() as u8);
            }
            #[cfg(not(windows))]
            {
                eprintln!("--injection-lab requires Windows (Win32 injection lab)");
                return ExitCode::from(2);
            }
        }
        Some("--help") | Some("-h") => {
            println!(
                "sones — offline medical dictation\n\nUSAGE:\n    sones-cli [--help | --version | --licenses | --devices | --transcribe <file.wav> [--json] | --injection-lab | --headless]\n    sones-cli eval <record|sheet|check|run|splits> ...   (real-speech evaluation; `sones-cli eval --help`)\n\nEXECUTABLES:\n    sones.exe is the desktop app: it opens no console window and logs to\n    %LOCALAPPDATA%\\Sones\\logs\\sones.log (no transcript text).\n    sones-cli.exe takes the same options in a console (scripts, tests);\n    without arguments it runs the desktop app with its log on the console.\n\nDEFAULT (no arguments, Windows):\n    Starts the dictation app: a small always-on-top overlay that never\n    takes focus. Put the cursor where the text should go, press the\n    hotkey (ui.hotkey, default Ctrl+Alt+Space) or the overlay's Start\n    button, speak, then press it again to stop. The final text is typed\n    into the window that had focus when you started; if that window is\n    gone or changed, the text is not typed elsewhere: it is kept as\n    untyped text (right-click menu: copy, show, clear).\n\nCONFIG:\n    SONES_CONFIG=<path> or the platform config dir; see config/default.toml\n\nTRANSCRIBE:\n    Loads the local ASR models once (no network), runs a streaming\n    recognition session over a local WAV recording and prints the final\n    transcript to stdout. Measurements go to stderr. With --json the line is\n    {{\"raw\": recognizer text, \"text\": final text}} (benchmarks).\n\nINJECTION LAB (Windows only):\n    Interactive Win32 test utility for SYNTHETIC text only: exercises\n    focus capture, no-activate overlay behavior, SendInput/clipboard\n    injection and the recovery buffer. Never injects real transcripts."
            );
            return ExitCode::SUCCESS;
        }
        Some("--headless") => return run_headless(),
        Some("eval") => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            return ExitCode::from(crate::eval::cli::main(&args));
        }
        Some(other) => {
            eprintln!("unknown argument: {other} (try --help)");
            return ExitCode::from(2);
        }
        None => {}
    }
    run_interactive(frontend)
}

/// Default mode. On a Windows build with audio (`cpal`) this is the real
/// desktop app: overlay, global hotkey, microphone, ASR and injection.
/// Elsewhere there is no interactive product, so it explains that instead
/// of silently running a no-op loop.
fn run_interactive(frontend: Frontend) -> ExitCode {
    #[cfg(all(windows, feature = "cpal"))]
    {
        let _instance_guard = match acquire_instance() {
            Ok(Some(guard)) => guard,
            Ok(None) => return ExitCode::SUCCESS,
            Err(code) => return code,
        };
        let config = match Config::load(None) {
            Ok(config) => config,
            Err(err) => {
                eprintln!("fatal: {err}");
                if frontend == Frontend::Desktop {
                    crate::windows::show_fatal_error(&startup_error_fa(&err.to_string(), None));
                }
                return ExitCode::FAILURE;
            }
        };
        let log_file = init_logging(frontend, &config.log.level);
        match crate::app::desktop::run(config) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                tracing::error!(error = %err, "fatal");
                eprintln!("fatal: {err}");
                if frontend == Frontend::Desktop {
                    crate::windows::show_fatal_error(&startup_error_fa(
                        &err.to_string(),
                        log_file.as_deref(),
                    ));
                }
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(all(windows, feature = "cpal")))]
    {
        let _ = frontend;
        eprintln!(
            "the interactive dictation app needs a Windows build with the `cpal` feature; \
             use --transcribe, --devices or --headless here (see --help)"
        );
        ExitCode::from(2)
    }
}

/// Logging for the interactive app: `sones.exe` writes the log file (it
/// has no console); `sones-cli.exe` writes stderr. Returns the log file
/// path when one is used. When the file cannot be opened, the log goes to
/// stderr and a warning says why.
pub fn init_logging(frontend: Frontend, level: &str) -> Option<std::path::PathBuf> {
    if frontend == Frontend::Console {
        diagnostics::init_from_name(level);
        return None;
    }
    let path = diagnostics::log_file_path();
    match diagnostics::init_file_from_name(level, &path) {
        Ok(()) => Some(path),
        Err(err) => {
            diagnostics::init_from_name(level);
            tracing::warn!(path = %path.display(), error = %err, "cannot open the log file; logging to stderr");
            None
        }
    }
}

/// Persian message for a fatal start-up error (message box of `sones.exe`).
/// The technical detail is an error message (never transcript text).
pub fn startup_error_fa(detail: &str, log_file: Option<&std::path::Path>) -> String {
    let mut message = format!("سونس اجرا نشد.\n\n{detail}");
    if let Some(path) = log_file {
        message.push_str(&format!("\n\nجزئیات در فایل گزارش:\n{}", path.display()));
    }
    message
}

#[cfg(all(windows, feature = "cpal"))]
fn acquire_instance() -> Result<Option<crate::app::single_instance::SingleInstance>, ExitCode> {
    match crate::app::single_instance::SingleInstance::acquire() {
        Ok(Some(guard)) => Ok(Some(guard)),
        Ok(None) => {
            eprintln!("sones is already running for this user");
            Ok(None)
        }
        Err(err) => {
            eprintln!("cannot acquire the single-instance guard: {err}");
            Err(ExitCode::FAILURE)
        }
    }
}

/// `--headless`: the pre-overlay session loop with a no-op UI, kept for
/// diagnostics. It never captures a microphone or injects text.
fn run_headless() -> ExitCode {
    // Hold one process-wide instance for the interactive application lifetime.
    // CLI utility modes above remain independently invocable.
    let _instance_guard = match crate::app::single_instance::SingleInstance::acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            eprintln!("sones is already running for this user");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("cannot acquire the single-instance guard: {err}");
            return ExitCode::FAILURE;
        }
    };

    // Config first (its level configures logging); parse errors go to stderr
    // directly because logging is not up yet.
    let config = match Config::load(None) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("fatal: {err}");
            return ExitCode::FAILURE;
        }
    };
    diagnostics::init_from_name(&config.log.level);

    match app::run_with(config, Box::new(NullUi::idle())) {
        Ok(summary) if summary.clean => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            tracing::error!(error = %err, "fatal");
            ExitCode::FAILURE
        }
    }
}

/// Transcribe a local WAV recording through the full streaming stack
/// (`--transcribe`): load models once → validate → open a streaming
/// session → push 16 kHz mono frames → handle every engine event →
/// graceful finish. The transcript goes to stdout; text-free measurements
/// go to stderr (medical transcripts are never logged).
fn transcribe(path: &str, json: bool) -> ExitCode {
    use std::time::Instant;

    use crate::asr::transcript::Transcript;
    use crate::asr::{AsrEngine, EngineConfig};
    use crate::audio::read_wav_mono_16k;
    use crate::session::Session;

    let config = match Config::load(None) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("fatal: {err}");
            return ExitCode::FAILURE;
        }
    };
    diagnostics::init_from_name(&config.log.level);
    // File mode keeps the tinypar paragraph model (the transcript is
    // printed whole); live dictation leaves it out (`EngineConfig::from_config`).
    let engine_cfg = EngineConfig::for_file(&config);

    // 1. Models: local assets only, loaded once, validated.
    let t0 = Instant::now();
    let models = match crate::asr::tiny::AsrModels::load(&engine_cfg) {
        Ok(models) => models,
        Err(err) => {
            eprintln!("fatal: {err}");
            return ExitCode::FAILURE;
        }
    };
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;

    // 2. Audio: local WAV → mono f32 at 16 kHz.
    let (samples, info) = match read_wav_mono_16k(std::path::Path::new(path)) {
        Ok(x) => x,
        Err(err) => {
            eprintln!("fatal: {err}");
            return ExitCode::FAILURE;
        }
    };

    // 3. One streaming dictation session over the recording.
    let engine = match models.new_session(&engine_cfg) {
        Ok(engine) => engine,
        Err(err) => {
            eprintln!("fatal: {err}");
            return ExitCode::FAILURE;
        }
    };
    let languages = engine.languages().to_vec();
    let mut session = Session::new(Box::new(engine));
    let mut transcript = Transcript::new();
    if session.start().is_err() {
        eprintln!("fatal: session did not start");
        return ExitCode::FAILURE;
    }
    let t1 = Instant::now();
    let chunk = 8000; // 0.5 s of 16 kHz mono
    let mut events = 0usize;
    let mut first_partial_ms: Option<f64> = None;
    // Same consumer-side front-end as live dictation (DC removal + high-pass).
    let mut front_end =
        crate::audio::FrontEnd::new(crate::audio::FrontEndConfig::from_audio(&config.audio));
    let mut frame_buf = vec![0.0f32; chunk];
    for frame in samples.chunks(chunk) {
        let frame = {
            let buf = &mut frame_buf[..frame.len()];
            buf.copy_from_slice(frame);
            front_end.process(buf);
            &*buf
        };
        match session.push(frame) {
            Ok(batch) => {
                if first_partial_ms.is_none()
                    && batch
                        .iter()
                        .any(|event| matches!(event, crate::asr::AsrEvent::Partial { .. }))
                {
                    first_partial_ms = Some(t1.elapsed().as_secs_f64() * 1e3);
                }
                events += batch.len();
                transcript.extend(batch);
            }
            Err(err) => {
                eprintln!("fatal: {err}");
                return ExitCode::FAILURE;
            }
        }
    }
    let finalize_started = Instant::now();
    let finalize_ms = match session.finalize() {
        Ok(batch) => {
            events += batch.len();
            transcript.extend(batch);
            finalize_started.elapsed().as_secs_f64() * 1e3
        }
        Err(err) => {
            eprintln!("fatal: {err}");
            return ExitCode::FAILURE;
        }
    };
    transcript.finish();
    let decode_ms = t1.elapsed().as_secs_f64() * 1e3;

    // 4. Result: committed text only (provisional discarded at finish),
    //    normalized and terminology-processed by the deterministic medical
    //    text pipeline when enabled (config [processing]).
    let logical = transcript.committed_text();
    let printed = if config.processing.enabled {
        use crate::processing::{NormalizeOptions, Pipeline, TermStyle};
        // Same pipeline settings as the desktop app (src/app/composition.rs),
        // so benchmarks measure the text users get (term_style, fillers).
        let pipeline = match Pipeline::new(
            NormalizeOptions {
                digits: config.processing.digit_style(),
            },
            config.processing.enable_context_dependent_terms,
        ) {
            Ok(pipeline) => pipeline
                .with_remove_fillers(config.processing.remove_fillers)
                .with_term_style(TermStyle::from_config(&config.processing.term_style)),
            Err(err) => {
                eprintln!("fatal: {err}");
                return ExitCode::FAILURE;
            }
        };
        pipeline.process(&logical).text
    } else {
        logical.clone()
    };
    if json {
        // Benchmark mode (`--json`, v0.3.1): the recognizer's committed text
        // and the final text on one line, so a benchmark can check that the
        // text pipeline kept every number, unit and negation.
        println!(
            "{{\"raw\":{},\"text\":{}}}",
            json_string(&logical),
            json_string(&printed)
        );
    } else {
        println!("{}", printed);
    }

    // Text-free measurements (no transcript content in logs).
    let seconds = samples.len() as f64 / 16_000.0;
    let first_partial = first_partial_ms
        .map(|ms| format!("{ms:.0} ms"))
        .unwrap_or_else(|| "n/a".into());
    eprintln!(
        "models: {load_ms:.0} ms load (languages: {}); audio: {seconds:.2} s from {} ({} Hz, {} ch); decode: {decode_ms:.0} ms (RTF {:.2}); first_partial: {first_partial}; finalization: {finalize_ms:.0} ms; events: {events}; result: {}; front-end: {}; tinypar: {}",
        languages.join(", "),
        path,
        info.sample_rate,
        info.channels,
        decode_ms / 1e3 / seconds.max(1e-9),
        transcript.summary(),
        if front_end.enabled() {
            format!("dc+hpf {:.0} Hz", config.audio.highpass_hz)
        } else {
            "off".into()
        },
        if engine_cfg.para_enabled() {
            "configured"
        } else {
            "off"
        },
    );
    ExitCode::SUCCESS
}

/// A JSON string literal (RFC 8259 escaping).
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// List capture devices (`--devices`). Informational: always exits 0,
/// printing either the device table or why listing is unavailable.
fn list_devices() {
    #[cfg(feature = "cpal")]
    {
        use crate::audio::CaptureHost;
        let host = crate::audio::cpal_host::CpalHost::new();
        match host.devices() {
            Ok(devices) if devices.is_empty() => {
                println!("no input devices found");
            }
            Ok(devices) => {
                for d in devices {
                    let marker = if d.is_default { " (default)" } else { "" };
                    println!(
                        "{}{} — {} Hz, {} ch, {:?}",
                        d.name,
                        marker,
                        d.default_sample_rate,
                        d.max_input_channels,
                        d.default_sample_format
                    );
                }
            }
            Err(err) => println!("cannot enumerate devices: {err}"),
        }
    }
    #[cfg(not(feature = "cpal"))]
    {
        println!("device listing requires the `cpal` capture feature (build with --features cpal)");
    }
}
