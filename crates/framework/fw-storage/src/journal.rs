//! Append-only, replayable command journal (`commands.jsonl`).
//!
//! Records command envelopes, stages (`accepted` / `committed` / `rejected`),
//! sequence numbers, and resulting revisions — never binary pixel payloads.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fw_protocol::{CommandResponse, CommandStatus, Envelope, ProtocolCommand, ProtocolError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::paths;
use crate::store::write_bytes_atomically;

pub const JOURNAL_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalStage {
    Accepted,
    Committed,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalRecord<C> {
    pub schema_version: u32,
    pub seq: u64,
    pub timestamp_ms: u64,
    pub boot_id: String,
    pub app_id: String,
    pub instance_id: String,
    pub id: String,
    pub source: fw_protocol::ClientKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    pub command_name: String,
    pub stage: JournalStage,
    pub revision: u64,
    pub ok: bool,
    pub replayable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    pub command: C,
}

pub struct Journal {
    path: Option<PathBuf>,
    boot_id: String,
    app_id: String,
    instance_id: String,
    seq: AtomicU64,
}

impl Journal {
    pub fn new(
        dir: &Path,
        boot_id: impl Into<String>,
        app_id: impl Into<String>,
        instance_id: impl Into<String>,
    ) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("commands.jsonl");
        let existing_seq = if path.is_file() {
            File::open(&path)
                .map(|f| BufReader::new(f).lines().count() as u64)
                .unwrap_or(0)
        } else {
            0
        };
        Ok(Self {
            path: Some(path),
            boot_id: boot_id.into(),
            app_id: app_id.into(),
            instance_id: instance_id.into(),
            seq: AtomicU64::new(existing_seq + 1),
        })
    }

    pub fn disabled() -> Self {
        Self {
            path: None,
            boot_id: "disabled".to_owned(),
            app_id: String::new(),
            instance_id: String::new(),
            seq: AtomicU64::new(1),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn record_dispatch<C: ProtocolCommand>(
        &self,
        envelope: &Envelope<C>,
        response: &CommandResponse,
    ) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if response.deduplicated {
            return Ok(());
        }
        let stage = match response.status {
            CommandStatus::Accepted => JournalStage::Accepted,
            CommandStatus::Completed => JournalStage::Committed,
            CommandStatus::Failed => JournalStage::Rejected,
        };
        let paths = envelope
            .command
            .journal_paths()
            .into_iter()
            .map(sanitize_path)
            .collect();
        let record = JournalRecord {
            schema_version: JOURNAL_SCHEMA_VERSION,
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            timestamp_ms: now_ms(),
            boot_id: self.boot_id.clone(),
            app_id: self.app_id.clone(),
            instance_id: self.instance_id.clone(),
            id: envelope.id.clone(),
            source: envelope.source,
            expected_revision: envelope.expected_revision,
            idempotency_key: envelope.idempotency_key.clone(),
            command_name: envelope.command.command_name().to_owned(),
            stage,
            revision: response.revision,
            ok: response.ok,
            replayable: envelope.command.is_replayable(),
            message: response.message.clone(),
            error: response.error.clone(),
            paths,
            command: envelope.command.clone(),
        };
        let line =
            serde_json::to_string(&record).map_err(|e| std::io::Error::other(e.to_string()))?;
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        writeln!(file, "{line}")?;
        file.flush()
    }

    pub fn export_to(&self, destination: &Path) -> std::io::Result<usize> {
        let Some(src) = &self.path else {
            write_bytes_atomically(b"", destination)?;
            return Ok(0);
        };
        if !src.is_file() {
            write_bytes_atomically(b"", destination)?;
            return Ok(0);
        }
        let bytes = std::fs::read(src)?;
        let count = bytes
            .split(|&b| b == b'\n')
            .filter(|l| !l.is_empty())
            .count();
        write_bytes_atomically(&bytes, destination)?;
        Ok(count)
    }

    pub fn read_records<C: DeserializeOwned>(
        path: &Path,
        limit: Option<usize>,
    ) -> std::io::Result<Vec<JournalRecord<C>>> {
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut records = Vec::new();
        for (idx, line) in reader.lines().enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let record = serde_json::from_str::<JournalRecord<C>>(&line).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("corrupt journal record at line {}: {e}", idx + 1),
                )
            })?;
            records.push(record);
        }
        if let Some(limit) = limit
            && records.len() > limit
        {
            let start = records.len() - limit;
            records = records.split_off(start);
        }
        Ok(records)
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

pub fn sanitize_path(raw: &str) -> String {
    let home = paths::home_dir();
    let home = home.to_string_lossy();
    if !home.is_empty() && raw.starts_with(home.as_ref()) {
        format!("~{}", &raw[home.len()..])
    } else {
        raw.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{AppBranding, AppIdentity, Profile, sanitize_instance_id};
    use crate::paths::AppPaths;
    use crate::store::{load_json_or_recover, write_json_atomically};
    use fw_protocol::ClientKind;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct SampleCmd {
        path: String,
    }

    impl ProtocolCommand for SampleCmd {
        fn command_name(&self) -> &str {
            "open"
        }
        fn journal_paths(&self) -> Vec<&str> {
            vec![self.path.as_str()]
        }
    }

    #[test]
    fn instance_id_rejects_path_traversal() {
        assert!(sanitize_instance_id("demo-01_a.b").is_ok());
        assert!(sanitize_instance_id("").is_err());
        assert!(sanitize_instance_id("..").is_err());
        assert!(sanitize_instance_id("../escape").is_err());
        assert!(sanitize_instance_id("a/b").is_err());
    }

    #[test]
    fn two_apps_same_sandbox_and_instance_do_not_collide() {
        let root = std::env::temp_dir().join(format!("fw-storage-iso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let b_a = AppBranding::simple("alpha", "io.example.Alpha", "Alpha", "ALPHA");
        let b_b = AppBranding::simple("beta", "io.example.Beta", "Beta", "BETA");
        let id_a = AppIdentity::new(
            b_a,
            Profile::Sandbox(root.clone()),
            Some("demo"),
            "0.1.0",
            1,
        )
        .unwrap();
        let id_b = AppIdentity::new(
            b_b,
            Profile::Sandbox(root.clone()),
            Some("demo"),
            "0.1.0",
            1,
        )
        .unwrap();

        let paths_a = AppPaths::for_identity(&id_a);
        let paths_b = AppPaths::for_identity(&id_b);

        assert_ne!(paths_a.socket_path, paths_b.socket_path);
        assert_ne!(paths_a.state_dir, paths_b.state_dir);
        assert_ne!(paths_a.journal_file(), paths_b.journal_file());
        assert_ne!(paths_a.screenshot_dir, paths_b.screenshot_dir);

        paths_a.ensure_runtime_dirs().unwrap();
        paths_b.ensure_runtime_dirs().unwrap();

        write_json_atomically(
            &serde_json::json!({"owner": "alpha"}),
            &paths_a.config_file(),
        )
        .unwrap();
        write_json_atomically(
            &serde_json::json!({"owner": "beta"}),
            &paths_b.config_file(),
        )
        .unwrap();

        let (loaded_a, warn_a) = load_json_or_recover::<serde_json::Value, _, _>(
            &paths_a.config_file(),
            "cfg-a",
            |v| (v, false),
            || serde_json::json!({}),
        );
        let (loaded_b, warn_b) = load_json_or_recover::<serde_json::Value, _, _>(
            &paths_b.config_file(),
            "cfg-b",
            |v| (v, false),
            || serde_json::json!({}),
        );
        assert!(warn_a.is_none());
        assert!(warn_b.is_none());
        assert_eq!(loaded_a["owner"], "alpha");
        assert_eq!(loaded_b["owner"], "beta");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn journal_records_and_exports_cleanly() {
        let root = std::env::temp_dir().join(format!("fw-journal-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let journal = Journal::new(&root.join("journal"), "boot-1", "io.test.App", "demo").unwrap();
        let env = Envelope::new(
            "cmd-1",
            ClientKind::Cli,
            SampleCmd {
                path: "/tmp/pic.png".to_owned(),
            },
        );
        let resp = CommandResponse::completed("cmd-1", 1);
        journal.record_dispatch(&env, &resp).unwrap();

        let export_path = root.join("exported.jsonl");
        let exported_count = journal.export_to(&export_path).unwrap();
        assert_eq!(exported_count, 1);

        let records: Vec<JournalRecord<SampleCmd>> =
            Journal::read_records(&export_path, None).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].seq, 1);
        assert_eq!(records[0].stage, JournalStage::Committed);
        assert_eq!(records[0].revision, 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
