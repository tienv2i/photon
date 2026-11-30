//! Pure headless verification runner (`photon-image-viewer-headless`).
//!
//! Compiles and runs with zero GUI, windowing, thumbnail, or OpenGL/Vulkan dependencies
//! (verified with `DISPLAY` and `WAYLAND_DISPLAY` unset).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use comp_image::DecodeLimits;
use fw_observe::DebugRouter;
use viewer_host::{
    HeadlessRegionRequest, HostLaunchConfig, StartedViewerHost, replay_journal_file,
    run_region_job_headless,
};
use viewer_protocol::{IoModeSetting, ViewerRegionOperation};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRegionOperation {
    Ocr,
    Translate,
    #[value(name = "ocr-translate", alias = "both")]
    OcrTranslate,
}

impl From<CliRegionOperation> for ViewerRegionOperation {
    fn from(v: CliRegionOperation) -> Self {
        match v {
            CliRegionOperation::Ocr => Self::Ocr,
            CliRegionOperation::Translate => Self::Translate,
            CliRegionOperation::OcrTranslate => Self::OcrTranslate,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliIoMode {
    Auto,
    Fast,
    Conservative,
    Manual,
}

impl From<CliIoMode> for IoModeSetting {
    fn from(v: CliIoMode) -> Self {
        match v {
            CliIoMode::Auto => Self::Auto,
            CliIoMode::Fast => Self::Fast,
            CliIoMode::Conservative => Self::Conservative,
            CliIoMode::Manual => Self::Manual,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-viewer-headless",
    version,
    about = "Headless service & sandbox replay runner for Photon Viewer"
)]
struct Cli {
    #[arg(long)]
    profile: Option<String>,

    #[arg(long)]
    sandbox_dir: Option<PathBuf>,

    #[arg(long, default_value = "default")]
    instance: String,

    #[arg(long)]
    config: Option<PathBuf>,

    #[arg(long)]
    max_dimension: Option<u32>,

    #[arg(long, value_enum)]
    io_mode: Option<CliIoMode>,

    /// Run one-shot deterministic journal replay and print JSON report instead of starting IPC.
    #[arg(long)]
    replay: Option<PathBuf>,

    /// Run one OCR/Translate job on `--region-rect` and print a JSON report (no IPC server).
    #[arg(long, value_enum, requires = "region_rect")]
    region_operation: Option<CliRegionOperation>,

    /// Normalized source rectangle for `--region-operation`, as `x,y,w,h` (`0..1`).
    #[arg(long)]
    region_rect: Option<String>,

    /// Preferred plugin id for the one-shot region job.
    #[arg(long)]
    region_plugin: Option<String>,

    /// Target language for the one-shot region job.
    #[arg(long)]
    region_target_lang: Option<String>,

    /// Source language for the one-shot region job (`auto` = detect).
    #[arg(long)]
    region_source_lang: Option<String>,

    #[arg(long)]
    stop_on_error: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Optional initial PNG/JPEG files to open.
    files: Vec<String>,
}

/// Parse `x,y,w,h` into a normalized source rectangle (`0..=1`).
fn parse_region_rect(raw: &str) -> Result<[f32; 4], String> {
    let parts: Vec<f32> = raw
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid --region-rect '{raw}': expected 4 floats 'x,y,w,h'"))?;
    if parts.len() != 4 {
        return Err(format!(
            "invalid --region-rect '{raw}': expected 4 values 'x,y,w,h', got {}",
            parts.len()
        ));
    }
    let [x, y, w, h] = [parts[0], parts[1], parts[2], parts[3]];
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || w <= 0.0
        || h <= 0.0
        || x + w > 1.0001
        || y + h > 1.0001
    {
        return Err(format!(
            "invalid --region-rect '{raw}': values must satisfy 0<=x,y and x+w,y+h<=1"
        ));
    }
    Ok([x, y, w, h])
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if let Some(operation) = cli.region_operation {
        let Some(raw_rect) = cli.region_rect.as_deref() else {
            eprintln!(
                "{}",
                serde_json::json!({
                    "code": "invalid_region_rect",
                    "message": "--region-operation requires --region-rect x,y,w,h"
                })
            );
            return ExitCode::FAILURE;
        };
        let rect = match parse_region_rect(raw_rect) {
            Ok(rect) => rect,
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "invalid_region_rect", "message": err })
                );
                return ExitCode::FAILURE;
            }
        };
        let Some(path) = cli.files.first() else {
            eprintln!(
                "{}",
                serde_json::json!({
                    "code": "missing_input",
                    "message": "--region-operation needs one image path"
                })
            );
            return ExitCode::FAILURE;
        };
        let mut params = std::collections::BTreeMap::new();
        if let Some(lang) = cli.region_source_lang {
            params.insert("source_language".to_owned(), serde_json::json!(lang));
        }
        if let Some(lang) = cli.region_target_lang {
            params.insert("target_language".to_owned(), serde_json::json!(lang));
        }
        let mut limits = DecodeLimits::default();
        if let Some(max_dim) = cli.max_dimension {
            limits.max_dimension = max_dim;
            limits.max_pixels = u64::from(max_dim) * u64::from(max_dim);
        }
        return match run_region_job_headless(
            cli.profile.as_deref(),
            cli.sandbox_dir.clone(),
            limits,
            HeadlessRegionRequest {
                path: PathBuf::from(path),
                rect,
                operation: operation.into(),
                plugin_id: cli.region_plugin,
                params,
            },
        ) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "region_job_failed", "message": err })
                );
                ExitCode::FAILURE
            }
        };
    }

    if let Some(replay_path) = cli.replay.as_deref() {
        let mut limits = DecodeLimits::default();
        if let Some(max_dim) = cli.max_dimension {
            limits.max_dimension = max_dim;
            limits.max_pixels = u64::from(max_dim) * u64::from(max_dim);
        }
        return match replay_journal_file(replay_path, limits, cli.stop_on_error) {
            Ok(val) => {
                let divergences = val["report"]["divergences"].as_u64().unwrap_or(0);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned())
                );
                if divergences == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(2)
                }
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "code": "replay_failed", "message": err })
                );
                ExitCode::FAILURE
            }
        };
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("failed to build tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    let host = match StartedViewerHost::start_on(
        rt.handle(),
        HostLaunchConfig {
            profile: cli.profile,
            sandbox_dir: cli.sandbox_dir,
            instance: cli.instance,
            mode: "headless".to_owned(),
            config_path: cli.config,
            max_dimension_override: cli.max_dimension,
            io_mode_override: cli.io_mode.map(Into::into),
            initial_files: cli.files,
            with_stderr_log: !cli.quiet_stderr,
            filmstrip_diag: None,
            viewport_diag: None,
            gpu_max_texture_side: None,
            focus_hook: None,
            repaint_hook: None,
        },
        DebugRouter::headless(),
    ) {
        Ok(h) => h,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "code": "startup_failed", "message": err })
            );
            return ExitCode::FAILURE;
        }
    };

    rt.block_on(async move {
        let mut quit_rx = host.quit_rx.clone();
        while !*quit_rx.borrow() {
            if quit_rx.changed().await.is_err() {
                break;
            }
        }
        host.shutdown().await;
    });

    ExitCode::SUCCESS
}
