//! Pure headless runner (`photon-image-manager-headless`).
//!
//! Compiles and runs with zero GUI, windowing, thumbnail GPU, or OpenGL dependencies.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use fw_observe::DebugRouter;
use manager_host::{HostLaunchConfig, StartedManagerHost, replay_journal_file};
use manager_protocol::IoModeSetting;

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
    name = "photon-image-manager-headless",
    version,
    about = "Headless service & sandbox replay runner for Photon Image Manager"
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

    #[arg(long, value_enum)]
    io_mode: Option<CliIoMode>,

    #[arg(long)]
    replay: Option<PathBuf>,

    #[arg(long)]
    stop_on_error: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Optional initial folder or image file to browse.
    target: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if let Some(replay_path) = cli.replay.as_deref() {
        return match replay_journal_file(replay_path, cli.stop_on_error) {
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

    let host = match StartedManagerHost::start_on(
        rt.handle(),
        HostLaunchConfig {
            profile: cli.profile,
            sandbox_dir: cli.sandbox_dir,
            instance: cli.instance,
            mode: "headless".to_owned(),
            config_path: cli.config,
            initial_target: cli.target,
            with_stderr_log: !cli.quiet_stderr,
            io_mode_override: cli.io_mode.map(Into::into),
            ..Default::default()
        },
        DebugRouter::headless(),
    ) {
        Ok(host) => host,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "code": "startup_failed", "message": err })
            );
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(
        target: "manager::headless",
        socket = %host.paths.socket_path.display(),
        "headless manager ready"
    );

    let mut quit_rx = host.quit_rx.clone();
    rt.block_on(async move {
        while !*quit_rx.borrow() {
            if quit_rx.changed().await.is_err() {
                break;
            }
        }
        host.shutdown().await;
    });

    ExitCode::SUCCESS
}
