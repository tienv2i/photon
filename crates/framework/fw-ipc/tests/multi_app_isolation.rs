#![cfg(all(feature = "server", unix))]

//! Scenario G — Multi-App & Multi-Instance Isolation Test:
//! Two distinct `AppCore` types (`AlphaCore` and `BetaCore`) with two distinct
//! `AppBranding`s (`io.example.Alpha` and `io.example.Beta`) share the exact same
//! sandbox root AND the exact same `--instance demo`.
//! Verifies zero collision across sockets, registries, configs, journals, and routing.

use std::sync::Arc;

use fw_ipc::server::{IpcServerControl, bind_socket, serve_with_control};
use fw_ipc::{IpcRequest, IpcResponse, send_once};
use fw_observe::{
    CapabilitySet, DebugRouter, DiagnosticsReport, InstanceStatusReport, ReadinessMilestones,
};
use fw_protocol::{ClientKind, CommandResponse, Envelope, ProtocolCommand, ProtocolError};
use fw_runtime::{AppCore, CoreRuntime};
use fw_shell::{InstanceRecord, register_instance};
use fw_storage::{AppBranding, AppIdentity, AppPaths, Journal, Profile, write_json_atomically};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

// --- App Alpha: Counter ---
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum AlphaCmd {
    Increment { step: i64 },
}

impl ProtocolCommand for AlphaCmd {
    fn command_name(&self) -> &str {
        "alpha_increment"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum AlphaQuery {
    Count,
}

struct AlphaCore(i64, u64);

impl AppCore for AlphaCore {
    type State = i64;
    type Command = AlphaCmd;
    type Query = AlphaQuery;
    type Event = i64;
    type Custom = ();

    fn snapshot(&self) -> Self::State {
        self.0
    }
    fn revision(&self) -> u64 {
        self.1
    }
    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
        match envelope.command {
            AlphaCmd::Increment { step } => {
                self.0 += step;
                self.1 += 1;
                CommandResponse::completed(envelope.id, self.1)
            }
        }
    }
    fn query(&self, _query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
        Ok(serde_json::json!({ "app": "alpha", "count": self.0, "revision": self.1 }))
    }
}

// --- App Beta: Key-Value Note ---
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum BetaCmd {
    SetLabel { text: String },
}

impl ProtocolCommand for BetaCmd {
    fn command_name(&self) -> &str {
        "beta_set_label"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum BetaQuery {
    Label,
}

struct BetaCore(String, u64);

impl AppCore for BetaCore {
    type State = String;
    type Command = BetaCmd;
    type Query = BetaQuery;
    type Event = String;
    type Custom = ();

    fn snapshot(&self) -> Self::State {
        self.0.clone()
    }
    fn revision(&self) -> u64 {
        self.1
    }
    fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
        match envelope.command {
            BetaCmd::SetLabel { text } => {
                self.0 = text;
                self.1 += 1;
                CommandResponse::completed(envelope.id, self.1)
            }
        }
    }
    fn query(&self, _query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
        Ok(serde_json::json!({ "app": "beta", "label": self.0, "revision": self.1 }))
    }
}

fn stub_status(app_id: &str, instance_id: &str) -> InstanceStatusReport {
    InstanceStatusReport {
        app_id: app_id.to_owned(),
        display_name: app_id.to_owned(),
        profile: "sandbox".to_owned(),
        instance_id: instance_id.to_owned(),
        mode: "headless".to_owned(),
        pid: std::process::id(),
        version: "0.1.0-dev".to_owned(),
        protocol_version: 1,
        boot_id: "boot-iso".to_owned(),
        revision: 0,
        content_generation: 0,
        shutting_down: false,
        readiness: ReadinessMilestones::default(),
        capabilities: CapabilitySet::headless_default(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_apps_same_instance_name_are_completely_isolated() {
    let shared_sandbox =
        std::env::temp_dir().join(format!("fw-multi-app-iso-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&shared_sandbox);

    let alpha_id = AppIdentity::new(
        AppBranding::simple("alpha-app", "io.example.Alpha", "Alpha", "ALPHA"),
        Profile::Sandbox(shared_sandbox.clone()),
        Some("demo"),
        "0.1.0-dev",
        1,
    )
    .unwrap();
    let beta_id = AppIdentity::new(
        AppBranding::simple("beta-app", "io.example.Beta", "Beta", "BETA"),
        Profile::Sandbox(shared_sandbox.clone()),
        Some("demo"),
        "0.1.0-dev",
        1,
    )
    .unwrap();

    let alpha_paths = AppPaths::for_identity(&alpha_id);
    let beta_paths = AppPaths::for_identity(&beta_id);
    alpha_paths.ensure_runtime_dirs().unwrap();
    beta_paths.ensure_runtime_dirs().unwrap();

    assert_ne!(alpha_paths.socket_path, beta_paths.socket_path);
    assert_ne!(alpha_paths.instance_file, beta_paths.instance_file);
    assert_ne!(alpha_paths.journal_file(), beta_paths.journal_file());

    write_json_atomically(
        &serde_json::json!({"theme": "alpha"}),
        &alpha_paths.config_file(),
    )
    .unwrap();
    write_json_atomically(
        &serde_json::json!({"theme": "beta"}),
        &beta_paths.config_file(),
    )
    .unwrap();

    let alpha_listener = bind_socket(&alpha_paths.socket_path).await.unwrap();
    let beta_listener = bind_socket(&beta_paths.socket_path).await.unwrap();

    let _alpha_reg = register_instance(
        &alpha_paths,
        &InstanceRecord::for_identity(&alpha_id, &alpha_paths, "headless"),
    )
    .unwrap();
    let _beta_reg = register_instance(
        &beta_paths,
        &InstanceRecord::for_identity(&beta_id, &beta_paths, "headless"),
    )
    .unwrap();

    let alpha_journal =
        Arc::new(Journal::new(&alpha_paths.journal_dir, "b-a", &alpha_id.app_id, "demo").unwrap());
    let beta_journal =
        Arc::new(Journal::new(&beta_paths.journal_dir, "b-b", &beta_id.app_id, "demo").unwrap());

    let alpha_core = CoreRuntime::spawn(AlphaCore(10, 0));
    let beta_core = CoreRuntime::spawn(BetaCore("init".to_owned(), 0));

    let (alpha_quit_tx, _) = watch::channel(false);
    let (beta_quit_tx, _) = watch::channel(false);

    let aj = alpha_journal.clone();
    let alpha_server = tokio::spawn(serve_with_control(
        alpha_listener,
        IpcServerControl {
            core: alpha_core.clone(),
            debug_router: DebugRouter::headless(),
            build_status: Arc::new(|| stub_status("io.example.Alpha.Sandbox", "demo")),
            build_diagnostics: Arc::new(|| DiagnosticsReport {
                status: stub_status("io.example.Alpha.Sandbox", "demo"),
                recent_errors: Vec::new(),
                journal_path: None,
                log_dir: String::new(),
                screenshot_dir: String::new(),
            }),
            on_dispatch_done: Some(Arc::new(move |env, resp| {
                let _ = aj.record_dispatch(env, resp);
            })),
            export_journal: Arc::new(|| Ok(Vec::new())),
            quit_tx: alpha_quit_tx.clone(),
        },
    ));

    let bj = beta_journal.clone();
    let beta_server = tokio::spawn(serve_with_control(
        beta_listener,
        IpcServerControl {
            core: beta_core.clone(),
            debug_router: DebugRouter::headless(),
            build_status: Arc::new(|| stub_status("io.example.Beta.Sandbox", "demo")),
            build_diagnostics: Arc::new(|| DiagnosticsReport {
                status: stub_status("io.example.Beta.Sandbox", "demo"),
                recent_errors: Vec::new(),
                journal_path: None,
                log_dir: String::new(),
                screenshot_dir: String::new(),
            }),
            on_dispatch_done: Some(Arc::new(move |env, resp| {
                let _ = bj.record_dispatch(env, resp);
            })),
            export_journal: Arc::new(|| Ok(Vec::new())),
            quit_tx: beta_quit_tx.clone(),
        },
    ));

    // Dispatch to Alpha and Beta independently
    let r_a: IpcResponse<i64> = send_once(
        &alpha_paths.socket_path,
        &IpcRequest::<AlphaCmd, AlphaQuery>::Dispatch {
            envelope: Envelope::new("a1", ClientKind::Cli, AlphaCmd::Increment { step: 5 }),
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(r_a, IpcResponse::Command { response } if response.ok && response.revision == 1)
    );

    let r_b: IpcResponse<String> = send_once(
        &beta_paths.socket_path,
        &IpcRequest::<BetaCmd, BetaQuery>::Dispatch {
            envelope: Envelope::new(
                "b1",
                ClientKind::Cli,
                BetaCmd::SetLabel {
                    text: "hello-beta".to_owned(),
                },
            ),
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(r_b, IpcResponse::Command { response } if response.ok && response.revision == 1)
    );

    // Sending Alpha's command to Beta's socket is cleanly rejected without mutating Beta!
    let cross: IpcResponse<String> = send_once(
        &beta_paths.socket_path,
        &IpcRequest::<AlphaCmd, AlphaQuery>::Dispatch {
            envelope: Envelope::new("cross", ClientKind::Cli, AlphaCmd::Increment { step: 99 }),
        },
    )
    .await
    .unwrap();
    assert!(matches!(cross, IpcResponse::Error { .. }));

    // Verify independent state & journals
    let q_a: IpcResponse<i64> = send_once(
        &alpha_paths.socket_path,
        &IpcRequest::<AlphaCmd, AlphaQuery>::Query {
            query: AlphaQuery::Count,
        },
    )
    .await
    .unwrap();
    let IpcResponse::Query { data: data_a } = q_a else {
        panic!("expected query data");
    };
    assert_eq!(data_a["count"], 15);

    let q_b: IpcResponse<String> = send_once(
        &beta_paths.socket_path,
        &IpcRequest::<BetaCmd, BetaQuery>::Query {
            query: BetaQuery::Label,
        },
    )
    .await
    .unwrap();
    let IpcResponse::Query { data: data_b } = q_b else {
        panic!("expected query data");
    };
    assert_eq!(data_b["label"], "hello-beta");

    let alpha_recs: Vec<fw_storage::JournalRecord<AlphaCmd>> =
        Journal::read_records(&alpha_paths.journal_file(), None).unwrap();
    let beta_recs: Vec<fw_storage::JournalRecord<BetaCmd>> =
        Journal::read_records(&beta_paths.journal_file(), None).unwrap();
    assert_eq!(alpha_recs.len(), 1);
    assert_eq!(beta_recs.len(), 1);
    assert_eq!(alpha_recs[0].command_name, "alpha_increment");
    assert_eq!(beta_recs[0].command_name, "beta_set_label");

    let _ =
        send_once::<AlphaCmd, AlphaQuery, i64>(&alpha_paths.socket_path, &IpcRequest::Quit).await;
    let _ =
        send_once::<BetaCmd, BetaQuery, String>(&beta_paths.socket_path, &IpcRequest::Quit).await;
    alpha_server.await.unwrap().unwrap();
    beta_server.await.unwrap().unwrap();
    alpha_core.shutdown().await;
    beta_core.shutdown().await;

    let _ = std::fs::remove_dir_all(&shared_sandbox);
}
