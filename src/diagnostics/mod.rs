//! Structured logging (tracing) and build information.
//!
//! Logging is initialized once at startup from the configured level. Events
//! are structured (fields, not interpolated strings) and written as plain
//! text: to stderr (`sones-cli.exe`, tests, CI) or, for the windowed
//! `sones.exe`, which has no console, to [`log_file_path`]. ANSI colors are
//! deliberately disabled. Events never carry transcript text.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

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

/// Set once the global subscriber is installed (stderr or file).
static INSTALLED: OnceLock<()> = OnceLock::new();

/// A log file larger than this at start-up is moved to `sones.log.1`
/// (replacing the previous one), so the log never grows without bound.
pub const LOG_ROTATE_BYTES: u64 = 2 * 1024 * 1024;

/// Initialize the global tracing subscriber. Subsequent calls are ignored
/// (tests may initialize early with their own level).
pub fn init(level: LevelFilter) {
    INSTALLED.get_or_init(|| {
        tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_target(false)
            .init();
    });
}

/// Log file of the windowed app: `%LOCALAPPDATA%\Sones\logs\sones.log` on
/// Windows (`$XDG_DATA_HOME/sones/logs/sones.log` elsewhere). Machine-local,
/// in the user's own profile, next to the recovery store.
pub fn log_file_path() -> PathBuf {
    crate::config::local_data_dir()
        .join("logs")
        .join("sones.log")
}

/// Open `path` for appending (creating its directory), after moving a file
/// larger than [`LOG_ROTATE_BYTES`] to `<name>.1`.
pub fn open_log_file(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > LOG_ROTATE_BYTES) {
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".1");
        let rotated = PathBuf::from(rotated);
        let _ = std::fs::remove_file(&rotated);
        std::fs::rename(path, &rotated)?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Initialize the global subscriber to append to the log file at `path`.
/// Fails (and installs nothing) when the file cannot be opened; ignored
/// like [`init`] when a subscriber is installed already.
pub fn init_file(level: LevelFilter, path: &Path) -> io::Result<()> {
    if INSTALLED.get().is_some() {
        return Ok(());
    }
    let file = open_log_file(path)?;
    INSTALLED.get_or_init(|| {
        tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(Mutex::new(file))
            .with_ansi(false)
            .with_target(false)
            .init();
    });
    Ok(())
}

/// [`init_file`] with a configured level name (unknown names: `info`).
pub fn init_file_from_name(level_name: &str, path: &Path) -> io::Result<()> {
    let level = parse_level(level_name);
    init_file(level.unwrap_or(LevelFilter::INFO), path)?;
    if level.is_none() {
        tracing::warn!(level = level_name, "unknown log level, using info");
    }
    Ok(())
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

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sones-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn log_file_lives_in_the_local_data_dir() {
        let path = log_file_path();
        assert!(path.starts_with(crate::config::local_data_dir()));
        assert!(path.ends_with(Path::new("logs").join("sones.log")));
    }

    #[test]
    fn open_log_file_creates_the_directory_and_appends() {
        use std::io::Write;
        let dir = temp_dir("append");
        let path = dir.join("logs").join("sones.log");
        writeln!(open_log_file(&path).unwrap(), "one").unwrap();
        writeln!(open_log_file(&path).unwrap(), "two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_log_file_rotates_a_large_log_once() {
        let dir = temp_dir("rotate");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sones.log");
        let rotated = dir.join("sones.log.1");
        std::fs::write(&rotated, b"older").unwrap();
        std::fs::write(&path, vec![b'x'; LOG_ROTATE_BYTES as usize + 1]).unwrap();
        drop(open_log_file(&path).unwrap());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert_eq!(
            std::fs::metadata(&rotated).unwrap().len(),
            LOG_ROTATE_BYTES + 1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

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
