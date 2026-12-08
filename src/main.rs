//! Sones entry point.
//!
//! Startup: load configuration → initialize logging → run the app loop.
//! The binary is the same on every platform; Windows-specific entry glue
//! (console control handling) lives in [`sones::windows`].

use std::process::ExitCode;

use sones::app;
use sones::config::Config;
use sones::diagnostics;
use sones::ui::NullUi;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--licenses") => {
            print!("{}", sones::license::report());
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
        Some("--devices") => {
            list_devices();
            return ExitCode::SUCCESS;
        }
        Some("--help") | Some("-h") => {
            println!(
                "sones — offline medical dictation\n\nUSAGE:\n    sones [--help | --version | --licenses | --devices]\n\nCONFIG:\n    SONES_CONFIG=<path> or the platform config dir; see config/default.toml"
            );
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("unknown argument: {other} (try --help)");
            return ExitCode::from(2);
        }
        None => {}
    }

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

/// List capture devices (`--devices`). Informational: always exits 0,
/// printing either the device table or why listing is unavailable.
fn list_devices() {
    #[cfg(feature = "cpal")]
    {
        use sones::audio::CaptureHost;
        let host = sones::audio::cpal_host::CpalHost::new();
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
