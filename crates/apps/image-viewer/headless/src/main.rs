//! Pure headless verification runner (`photon-image-viewer-headless`).
//!
//! Compiles and runs with zero GUI, windowing, thumbnail, or OpenGL/Vulkan dependencies
//! (verified with `DISPLAY` and `WAYLAND_DISPLAY` unset).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use comp_image::DecodeLimits;
use fw_observe::DebugRouter;
use viewer_host::{HostLaunchConfig, StartedViewerHost, replay_journal_file};
use viewer_protocol::IoModeSetting;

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
    about = "Headless service & sandbox replay runner for Photon Image Viewer"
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

    #[arg(long)]
    stop_on_error: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Optional initial PNG/JPEG files to open.
    files: Vec<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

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
