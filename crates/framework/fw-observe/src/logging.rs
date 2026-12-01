//! Structured JSONL file logging owned explicitly by host executables.

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use fw_storage::AppPaths;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Owned guard returned to the host executable; dropping flushes buffered logs.
pub struct LoggingGuard {
    _guard: WorkerGuard,
}

/// Initialize structured daily-rolled JSONL logging (plus optional stderr output).
/// Safe to call once per process; libraries never invoke this automatically.
pub fn init_jsonl_logging(
    paths: &AppPaths,
    log_prefix: &str,
    default_filter: &str,
    with_stderr: bool,
) -> Result<Option<LoggingGuard>, String> {
    paths
        .ensure_runtime_dirs()
        .map_err(|e| format!("cannot create runtime directories: {e}"))?;

    let appender = tracing_appender::rolling::daily(&paths.log_dir, log_prefix);
    let (writer, guard) = tracing_appender::non_blocking(appender);

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter));

    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().json().with_ansi(false).with_writer(writer));

    let init_res = if with_stderr {
        registry
            .with(fmt::layer().compact().with_writer(std::io::stderr))
            .try_init()
    } else {
        registry.try_init()
    };

    match init_res {
        Ok(()) => Ok(Some(LoggingGuard { _guard: guard })),
        // If another test/host in the same process already installed a subscriber, do not fail.
        Err(_) => Ok(None),
    }
}

pub fn latest_log_file(log_dir: &Path, log_prefix: &str) -> Option<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(log_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(log_prefix))
        })
        .collect();
    files.sort();
    files.pop()
}

pub fn read_log_entries(
    log_dir: &Path,
    log_prefix: &str,
    last: Option<usize>,
    request_id: Option<&str>,
) -> std::io::Result<Vec<serde_json::Value>> {
    let Some(file_path) = latest_log_file(log_dir, log_prefix) else {
        return Ok(Vec::new());
    };
    let file = File::open(file_path)?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(req_id) = request_id
            && !line.contains(req_id)
        {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) {
            entries.push(val);
        }
    }
    if let Some(limit) = last
        && entries.len() > limit
    {
        entries = entries.split_off(entries.len() - limit);
    }
    Ok(entries)
}
