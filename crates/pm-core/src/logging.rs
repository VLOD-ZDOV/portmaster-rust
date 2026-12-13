//! Logging setup.
//!
//! The Rust core keeps using `tracing` at call sites, but `pm-log` now owns the
//! writer, rotation, level filtering and the unexpected-log ring. A `tracing`
//! layer forwards every existing `tracing` event into pm-log.
//!
//! Log files are size-capped: each file rotates at 10 MiB and the whole log
//! directory is trimmed back to 100 MiB (oldest files first), so the logs can
//! never grow without bound. Point `--log-dir` at a tmpfs mount (for example
//! `/tmp/portmaster-logs`) to keep the logs entirely in RAM.

use std::time::Duration;

use pm_log::{Severity, StartConfig};

use crate::cli::Options;

/// Maximum size of a single log file before it is rotated.
const LOG_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// Maximum total size of all log files in the log directory.
const LOG_MAX_TOTAL_SIZE: u64 = 100 * 1024 * 1024;

/// Initializes logging, either to stdout or to a rotating log file, and routes
/// existing `tracing` events into it.
pub fn init(options: &Options) {
    let level = severity_from_str(&options.log_level);
    let config = StartConfig {
        level,
        to_stdout: options.log_to_stdout,
        log_dir: options.log_dir.clone(),
        version: crate::cli::version(),
        rotation: pm_log::Rotation {
            max_size: Some(LOG_MAX_FILE_SIZE),
            max_age: Duration::from_secs(30 * 24 * 60 * 60),
            max_total_size: Some(LOG_MAX_TOTAL_SIZE),
        },
    };

    let fallback = StartConfig {
        to_stdout: true,
        ..config.clone()
    };
    if let Err(error) = pm_log::start(config) {
        eprintln!("failed to initialize log file: {error}");
        if let Err(fallback_error) = pm_log::start(fallback) {
            eprintln!("failed to initialize fallback stdout logger: {fallback_error}");
        }
    }

    pm_log::install_tracing();
}

/// Parses a CLI level into a pm-log severity, warning on invalid input like Go
/// `log.Start`.
fn severity_from_str(level: &str) -> Severity {
    let parsed = Severity::parse_level(level);
    if parsed == Severity::None {
        eprintln!(
            "log warning: invalid log level {level:?}, falling back to level info"
        );
        Severity::Info
    } else {
        parsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_map_to_tracing_levels() {
        assert_eq!(Severity::Trace.to_tracing_level(), tracing::Level::TRACE);
        assert_eq!(Severity::Warning.to_tracing_level(), tracing::Level::WARN);
        assert_eq!(Severity::Critical.to_tracing_level(), tracing::Level::ERROR);
        assert_eq!(Severity::Info.to_tracing_level(), tracing::Level::INFO);
    }

    #[test]
    fn levels_map_to_pm_log_severities() {
        assert_eq!(severity_from_str("trace"), Severity::Trace);
        assert_eq!(severity_from_str("debug"), Severity::Debug);
        assert_eq!(severity_from_str("warning"), Severity::Warning);
        assert_eq!(severity_from_str("critical"), Severity::Critical);
        assert_eq!(severity_from_str("nonsense"), Severity::Info);
    }
}
