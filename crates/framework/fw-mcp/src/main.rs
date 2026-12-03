//! `photon-mcp` — Unified Code Mode MCP stdio gateway for Photon Image Suite.
//!
//! Runs at L1 with zero GUI, decoder, or L3 app dependencies.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use fw_mcp::{McpGatewayConfig, run_mcp_gateway};

#[derive(Debug, Parser)]
#[command(
    name = "photon-mcp",
    version,
    about = "Unified Code Mode MCP server (Rhai sandbox) for Photon Image Suite"
)]
struct Cli {
    /// Restrict discovery to a specific profile (`prod`, `dev`, or `sandbox`).
    #[arg(long)]
    profile: Option<String>,

    /// Sandbox root directory (switches discovery to `<sandbox-dir>/*/run/instances/*`).
    #[arg(long)]
    sandbox_dir: Option<PathBuf>,

    /// Default target app alias (e.g. `viewer`, `manager`, `editor`) when omitted in calls.
    #[arg(long)]
    app: Option<String>,

    /// Restrict discovery to a specific instance id (e.g. `default`, `demo`).
    #[arg(long)]
    instance: Option<String>,

    /// Default IPC timeout in milliseconds.
    #[arg(long, default_value_t = 5000)]
    timeout_ms: u64,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = McpGatewayConfig {
        profile: cli.profile,
        sandbox_dir: cli.sandbox_dir,
        app: cli.app,
        instance: cli.instance,
        timeout_ms: cli.timeout_ms,
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("photon-mcp: failed to build tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    match rt.block_on(run_mcp_gateway(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("photon-mcp: {err}");
            ExitCode::FAILURE
        }
    }
}
