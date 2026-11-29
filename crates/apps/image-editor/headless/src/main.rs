//! Pure headless runner (`photon-image-editor-headless`).
//!
//! Compiles and runs with zero GUI, windowing, or OpenGL dependencies.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use editor_host::{HostLaunchConfig, StartedEditorHost, replay_journal_file};
use fw_observe::DebugRouter;

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-editor-headless",
    version,
    about = "Headless service & sandbox replay runner for Photon Image Editor"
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
    replay: Option<PathBuf>,

    #[arg(long)]
    stop_on_error: bool,

    #[arg(long)]
    no_default_doc: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Optional initial file to open.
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

    let host = match StartedEditorHost::start_on(
        rt.handle(),
        HostLaunchConfig {
            profile: cli.profile,
            sandbox_dir: cli.sandbox_dir,
            instance: cli.instance,
            mode: "headless".to_owned(),
            config_path: cli.config,
            initial_target: cli.target,
            create_default_doc: !cli.no_default_doc,
            with_stderr_log: !cli.quiet_stderr,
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
        target: "editor::headless",
        socket = %host.paths.socket_path.display(),
        "headless editor ready"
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
