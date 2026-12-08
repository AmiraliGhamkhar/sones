//! Application startup, wiring, main loop and graceful shutdown.
//!
//! [`run_with`] is the composition root: it builds the engine from config,
//! wraps it in a [`Session`](crate::session::Session), installs OS shutdown
//! handling and runs the loop until the UI says Quit or shutdown is
//! requested. Teardown order is fixed and observable in tests:
//! stop accepting audio → finalize session (flush engine) → report.

pub mod shutdown;

use std::time::Duration;

use tracing::{error, info, warn};

use crate::asr::tiny::AsrModels;
use crate::asr::{AsrEngine, EngineConfig, NullEngine};
use crate::audio::{AudioSource, AudioSpec, NullAudioSource};
use crate::config::Config;
use crate::diagnostics;
use crate::error::Error;
use crate::processing::{Pipeline, WhitespaceStage};
use crate::session::{Session, SessionState};
use crate::ui::{Ui, UiCommand};
use crate::windows;

use shutdown::{Shutdown, ShutdownHandle};

/// How long the main loop sleeps between UI/shutdown polls.
const LOOP_POLL: Duration = Duration::from_millis(25);

/// Summary returned after a clean run (used by tests and diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitSummary {
    /// Events the engine produced during the run.
    pub engine_events: usize,
    /// True when teardown completed without errors.
    pub clean: bool,
}

/// Load the ASR models once per process (requirement: models stay in
/// memory while the application runs). `None` for the null engine.
pub fn load_models(config: &Config) -> Result<Option<AsrModels>, Error> {
    match config.asr.engine.as_str() {
        "null" => Ok(None),
        _ => Ok(Some(AsrModels::load(&EngineConfig::from_config(config))?)),
    }
}

/// Build one dictation session's engine on top of the loaded models.
fn build_engine(models: Option<&AsrModels>, config: &Config) -> Result<Box<dyn AsrEngine>, Error> {
    match models {
        None => Ok(Box::new(NullEngine::new(&config.app.language))),
        Some(models) => Ok(Box::new(
            models.new_session(&EngineConfig::from_config(config))?,
        )),
    }
}

/// Run the application with an explicit UI (composition root).
///
/// Startup order: log banner → engine load → audio source → session → OS
/// shutdown handler → main loop. Shutdown order: stop audio source →
/// finalize session (flush + freeze) → summary. Errors during teardown are
/// logged and reflected in [`ExitSummary::clean`]; the process still exits
/// through one path.
pub fn run_with(config: Config, mut ui: Box<dyn Ui>) -> Result<ExitSummary, Error> {
    let info = diagnostics::build_info();
    info!(
        version = info.version,
        target = info.target,
        profile = info.profile,
        commit = info.commit,
        language = %config.app.language,
        engine = %config.asr.engine,
        "starting sones"
    );

    let models = load_models(&config)?;
    if let Some(models) = &models {
        // Loggable: language codes, never transcript text (policy).
        info!(languages = ?models.languages(), "ASR models loaded");
    }
    let engine = build_engine(models.as_ref(), &config)?;
    let mut audio: Box<dyn AudioSource> =
        Box::new(NullAudioSource::new(AudioSpec::new(config.audio.block_ms)));
    let mut session = Session::new(engine);
    let pipeline = Pipeline::new().with_stage(WhitespaceStage);

    let shutdown = Shutdown::new();
    install_os_shutdown(shutdown.handle())?;
    info!(languages = ?session.languages(), "engine ready");

    let mut clean = true;

    // Audio capture starts with the session; the sink forwards samples to the
    // session on the capture thread in Phase 2. Phase 1 keeps the boundary
    // exercised: source start/stop participate in teardown ordering.
    if let Err(err) = audio.start(Box::new(|_samples| {})) {
        error!(error = %err, "audio source failed to start");
        clean = false;
    }
    session.start()?;
    ui.on_state(SessionState::Running);

    // Main loop: UI commands and shutdown requests.
    loop {
        if let Some(command) = ui.poll_command() {
            match command {
                UiCommand::Start => {
                    if let Err(err) = session.start() {
                        warn!(error = %err, "ignored Start command");
                    } else {
                        ui.on_state(SessionState::Running);
                    }
                }
                UiCommand::Stop => match session.finalize() {
                    Ok(events) => {
                        for event in events {
                            ui.on_event(event);
                        }
                        ui.on_state(SessionState::Stopped);
                    }
                    Err(err) => {
                        warn!(error = %err, "ignored Stop command");
                    }
                },
                UiCommand::Quit => break,
            }
        }
        if shutdown.requested() || windows::os_shutdown_requested() {
            info!("shutdown requested");
            break;
        }
        shutdown.wait_timeout(LOOP_POLL);
    }

    // Graceful teardown, in order: audio → session flush → summary.
    if let Err(err) = audio.stop() {
        warn!(error = %err, "audio source stop failed");
        clean = false;
    }
    match session.state() {
        SessionState::Running => match session.finalize() {
            Ok(events) => {
                for event in events {
                    ui.on_event(event);
                }
                ui.on_state(SessionState::Stopped);
            }
            Err(err) => {
                error!(error = %err, "session finalize failed during shutdown");
                clean = false;
                session.stop();
            }
        },
        _ => session.stop(),
    }

    let summary = ExitSummary {
        engine_events: session.stats().events,
        clean,
    };
    info!(
        engine_events = summary.engine_events,
        samples = session.stats().samples,
        clean = summary.clean,
        "shutdown complete"
    );
    // Keep the pipeline referenced for Phase 2 wiring without dead-code noise.
    let _ = pipeline.stage_names();
    Ok(summary)
}

fn install_os_shutdown(handle: ShutdownHandle) -> Result<(), Error> {
    windows::install_shutdown_handler(handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::NullUi;

    fn test_config() -> Config {
        let mut config = Config::default();
        config.asr.engine = "null".into();
        config
    }

    #[test]
    fn run_with_scripted_ui_exits_cleanly() {
        let ui = Box::new(NullUi::scripted([UiCommand::Quit]));
        let summary = run_with(test_config(), ui).unwrap();
        assert!(summary.clean);
    }

    #[test]
    fn stop_then_quit_flushes_session() {
        let ui = Box::new(NullUi::scripted([UiCommand::Stop, UiCommand::Quit]));
        let summary = run_with(test_config(), ui).unwrap();
        assert_eq!(summary.engine_events, 1); // NullEngine flush emits one event
        assert!(summary.clean);
    }

    #[test]
    fn invalid_engine_config_fails_at_startup() {
        let mut config = test_config();
        config.asr.engine = "tinyasr".into();
        config.asr.model = "/nonexistent/en-fa.tzf".into();
        let err = run_with(config, Box::new(NullUi::idle())).unwrap_err();
        assert!(matches!(err, Error::Asr(_)), "got: {err}");
    }
}
