//! Common CLI flags and IPC-dispatch helpers shared across Photon `*ctl` binaries.

use std::path::PathBuf;
use std::time::Duration;

use clap::Args;

/// Global CLI flags common to `photon-image-viewerctl`, `photon-image-managerctl`, and
/// `photon-image-editorctl`.
#[derive(Debug, Clone, Args)]
pub struct CommonCliArgs {
    #[arg(long)]
    pub profile: Option<String>,

    #[arg(long)]
    pub sandbox_dir: Option<PathBuf>,

    #[arg(long, default_value = "default")]
    pub instance: String,

    #[arg(long, default_value_t = 5_000)]
    pub timeout_ms: u64,

    #[arg(long)]
    pub expected_revision: Option<u64>,

    #[arg(long)]
    pub idempotency_key: Option<String>,

    #[arg(long)]
    pub pretty: bool,
}

impl CommonCliArgs {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.max(100))
    }
}
