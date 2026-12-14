use anyhow::{Context, Result};
use std::{fs::OpenOptions, path::{Path, PathBuf}};
use tracing_appender::{non_blocking, non_blocking::WorkerGuard};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

/// Default log location: `<temp dir>/camhub-supervisor.log` (usually /tmp).
pub fn default_path() -> PathBuf {
    std::env::temp_dir().join("camhub-supervisor.log")
}

/// Log to stderr and to `path` (appended, parent dirs created).
///
/// `level` is a default filter such as "info" or "camhub_supervisor=debug";
/// the `RUST_LOG` environment variable overrides it.
///
/// Keep the returned guard alive until exit: dropping it flushes the file.
pub fn init(path: &Path, level: &str) -> Result<WorkerGuard> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("cannot open log file {}", path.display()))?;
    let (file_writer, guard) = non_blocking(file);

    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));

    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(filter()))
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(file_writer)
                .with_ansi(false) // plain text so users can read/grep the file
                .with_filter(filter()),
        )
        .init();
    Ok(guard)
}
