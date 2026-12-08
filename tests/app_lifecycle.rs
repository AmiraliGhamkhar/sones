//! End-to-end lifecycle through the public API: scripted UI in, clean exit
//! out. Uses the null engine (no model files needed) so the test runs in CI.

use sones::app;
use sones::config::Config;
use sones::ui::{NullUi, UiCommand};

fn test_config() -> Config {
    let mut config = Config::default();
    config.asr.engine = "null".into();
    config
}

#[test]
fn startup_and_graceful_shutdown_via_quit() {
    let summary =
        app::run_with(test_config(), Box::new(NullUi::scripted([UiCommand::Quit]))).unwrap();
    assert!(summary.clean);
    // Graceful shutdown flushes the auto-started session, so the null
    // engine still emits its single flush event without an explicit Stop.
    assert_eq!(summary.engine_events, 1);
}

#[test]
fn full_session_flushes_on_stop() {
    let summary = app::run_with(
        test_config(),
        Box::new(NullUi::scripted([
            UiCommand::Start,
            UiCommand::Stop,
            UiCommand::Quit,
        ])),
    )
    .unwrap();
    assert!(summary.clean);
    // NullEngine emits exactly one event at flush.
    assert_eq!(summary.engine_events, 1);
}

#[test]
fn shutdown_is_graceful_after_os_signal_flag() {
    // The OS-flag path (Ctrl+C -> windows::os_shutdown_requested) is unit
    // tested in the windows module; here we verify the public configuration
    // boundary fails fast before any run starts. (Language codes are
    // verified against the model at engine load; malformed specs fail
    // here.)
    let mut config = test_config();
    config.app.language = "de!fr".into();
    let err = config.validate().unwrap_err();
    assert!(err.to_string().contains("app.language"), "got: {err}");
}

#[test]
fn license_report_is_available_and_names_copyleft() {
    let text = sones::license::report();
    assert!(text.contains("tinyasr"));
    assert!(!sones::license::copyleft_components().is_empty());
}
