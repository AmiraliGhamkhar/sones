//! Structured logging (tracing) and build information.
//!
//! Logging is initialized once at startup from the configured level. Events
//! are structured (fields, not interpolated strings) and written to stderr as
//! plain text so they work identically in a console, a CI log and a debugger
//! capture. ANSI colors are deliberately disabled: the release binary is a
//! windowed app whose stderr is often a plain log file.

use std::sync::OnceLock;

use tracing::level_filters::LevelFilter;

/// Build/runtime identification for diagnostics output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// Crate version (from Cargo.toml).
    pub version: &'static str,
    /// Target the binary was compiled for (`arch-os` from `std::env::consts`).
    pub target: String,
    /// Build profile ("debug" or "release").
    pub profile: &'static str,
    /// Source revision if provided at build time via `SONES_COMMIT`.
    pub commit: &'static str,
}

/// Parse a level name as accepted by `config.log.level`.
pub fn parse_level(name: &str) -> Option<LevelFilter> {
    match name {
        "off" => Some(LevelFilter::OFF),
        "error" => Some(LevelFilter::ERROR),
        "warn" => Some(LevelFilter::WARN),
        "info" => Some(LevelFilter::INFO),
        "debug" => Some(LevelFilter::DEBUG),
        "trace" => Some(LevelFilter::TRACE),
        _ => None,
    }
}

/// Initialize the global tracing subscriber. Subsequent calls are ignored
/// (tests may initialize early with their own level).
pub fn init(level: LevelFilter) {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_target(false)
            .init();
    });
}

/// Initialize logging from a configured level name; unknown names fall back
/// to `info` and are reported.
pub fn init_from_name(level_name: &str) {
    match parse_level(level_name) {
        Some(level) => init(level),
        None => {
            init(LevelFilter::INFO);
            tracing::warn!(level = level_name, "unknown log level, using info");
        }
    }
}

/// Build information for this binary.
pub fn build_info() -> BuildInfo {
    static INFO: OnceLock<BuildInfo> = OnceLock::new();
    INFO.get_or_init(|| BuildInfo {
        version: env!("CARGO_PKG_VERSION"),
        target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        commit: option_env!("SONES_COMMIT").unwrap_or("unknown"),
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_documented_levels() {
        for (name, expected) in [
            ("off", LevelFilter::OFF),
            ("error", LevelFilter::ERROR),
            ("warn", LevelFilter::WARN),
            ("info", LevelFilter::INFO),
            ("debug", LevelFilter::DEBUG),
            ("trace", LevelFilter::TRACE),
        ] {
            assert_eq!(parse_level(name), Some(expected), "level {name}");
        }
        assert_eq!(parse_level("verbose"), None);
    }

    #[test]
    fn build_info_is_populated() {
        let info = build_info();
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert!(!info.profile.is_empty());
    }
}
