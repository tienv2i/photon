//! Sandbox journal replay and external IPC JSON/JSONL automation scenario runner.
//!
//! Automation executes outside the actor via `fw-ipc` client calls with finite
//! deadlines so it can never deadlock the runtime actor.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use fw_observe::{
    DebugRequest, DebugResponse, ResizeUnit, ScreenshotRequest, WindowControlAction,
    WindowControlRequest, WindowResizeRequest,
};
use fw_protocol::{ClientKind, ERR_UNSUPPORTED, Envelope, ProtocolError};
use fw_storage::{JournalRecord, write_bytes_atomically};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayStepOutcome {
    pub seq: u64,
    pub command_name: String,
    pub skipped: bool,
    pub recorded_ok: bool,
    pub replay_ok: bool,
    pub recorded_revision: u64,
    pub replay_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayReport {
    pub total_records: usize,
    pub replayed: usize,
    pub skipped_non_replayable: usize,
    pub divergences: usize,
    pub final_revision: u64,
    pub steps: Vec<ReplayStepOutcome>,
}

/// Deterministically replay `records` against any domain state machine closure
/// `(envelope, current_revision) -> CommandResponse`.
pub fn replay_journal_records<C, F>(
    records: &[JournalRecord<C>],
    stop_on_error: bool,
    mut apply: F,
) -> ReplayReport
where
    C: fw_protocol::ProtocolCommand,
    F: FnMut(Envelope<C>) -> fw_protocol::CommandResponse,
{
    let mut replayed = 0usize;
    let mut skipped = 0usize;
    let mut divergences = 0usize;
    let mut last_rev = 0u64;
    let mut steps = Vec::with_capacity(records.len());

    for record in records {
        if !record.replayable || !record.command.is_replayable() {
            skipped += 1;
            steps.push(ReplayStepOutcome {
                seq: record.seq,
                command_name: record.command_name.clone(),
                skipped: true,
                recorded_ok: record.ok,
                replay_ok: record.ok,
                recorded_revision: record.revision,
                replay_revision: last_rev,
                error: None,
            });
            continue;
        }

        let env = Envelope::new(
            format!("replay-{}", record.id),
            ClientKind::Replay,
            record.command.clone(),
        );
        let resp = apply(env);
        last_rev = resp.revision;
        replayed += 1;

        if resp.ok != record.ok {
            divergences += 1;
        }
        let ok = resp.ok;
        steps.push(ReplayStepOutcome {
            seq: record.seq,
            command_name: record.command_name.clone(),
            skipped: false,
            recorded_ok: record.ok,
            replay_ok: ok,
            recorded_revision: record.revision,
            replay_revision: resp.revision,
            error: resp.error,
        });

        if stop_on_error && !ok {
            break;
        }
    }

    ReplayReport {
        total_records: records.len(),
        replayed,
        skipped_non_replayable: skipped,
        divergences,
        final_revision: last_rev,
        steps,
    }
}

fn default_wait_timeout_ms() -> u64 {
    5_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum ScenarioStep<C, Q> {
    Dispatch {
        command: C,
        #[serde(default)]
        expected_revision: Option<u64>,
        #[serde(default)]
        expect_ok: Option<bool>,
    },
    QueryAssert {
        query: Q,
        /// RFC 6901 JSON pointer into the returned query JSON (e.g. `"/current_index"`).
        pointer: String,
        equals: Value,
    },
    WaitStatus {
        #[serde(default)]
        min_revision: Option<u64>,
        #[serde(default)]
        min_generation: Option<u64>,
        #[serde(default)]
        require_content_ready: Option<bool>,
        #[serde(default)]
        require_gui_frame: Option<bool>,
        #[serde(default = "default_wait_timeout_ms")]
        timeout_ms: u64,
    },
    Screenshot {
        #[serde(default)]
        min_revision: Option<u64>,
        #[serde(default)]
        min_generation: Option<u64>,
        #[serde(default)]
        output: Option<PathBuf>,
        #[serde(default)]
        allow_unsupported: bool,
        #[serde(default = "default_wait_timeout_ms")]
        timeout_ms: u64,
    },
    ResizeWindow {
        width: u32,
        height: u32,
        #[serde(default)]
        unit: ResizeUnit,
        #[serde(default = "default_true_flag")]
        unmaximize: bool,
        #[serde(default)]
        allow_below_min: bool,
        #[serde(default)]
        allow_unsupported: bool,
        #[serde(default = "default_wait_timeout_ms")]
        timeout_ms: u64,
    },
    WindowControl {
        action: WindowControlAction,
        #[serde(default)]
        activation_token: Option<String>,
        #[serde(default)]
        allow_unsupported: bool,
        #[serde(default = "default_wait_timeout_ms")]
        timeout_ms: u64,
    },
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioFile<C, Q> {
    #[serde(default = "default_scenario_name")]
    pub name: String,
    pub steps: Vec<ScenarioStep<C, Q>>,
}

fn default_scenario_name() -> String {
    "scenario".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioStepResult {
    pub index: usize,
    pub step_kind: String,
    pub ok: bool,
    pub elapsed_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioReport {
    pub name: String,
    pub ok: bool,
    pub steps_executed: usize,
    pub total_elapsed_ms: f64,
    pub results: Vec<ScenarioStepResult>,
}

/// Parse either a JSON `ScenarioFile`, a JSON array of `ScenarioStep`, or JSONL steps.
pub fn parse_scenario<C: DeserializeOwned, Q: DeserializeOwned>(
    raw: &str,
) -> Result<ScenarioFile<C, Q>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("scenario file is empty".to_owned());
    }
    if trimmed.starts_with('{')
        && let Ok(file) = serde_json::from_str::<ScenarioFile<C, Q>>(trimmed)
    {
        return Ok(file);
    }
    if trimmed.starts_with('[') {
        let steps: Vec<ScenarioStep<C, Q>> = serde_json::from_str(trimmed)
            .map_err(|e| format!("invalid scenario JSON array: {e}"))?;
        return Ok(ScenarioFile {
            name: default_scenario_name(),
            steps,
        });
    }
    let mut steps = Vec::new();
    for (idx, line) in trimmed.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let step: ScenarioStep<C, Q> = serde_json::from_str(line)
            .map_err(|e| format!("invalid JSONL scenario step on line {}: {e}", idx + 1))?;
        steps.push(step);
    }
    Ok(ScenarioFile {
        name: default_scenario_name(),
        steps,
    })
}

pub async fn run_scenario_over_ipc<C, Q, E>(
    socket_path: &Path,
    scenario: &ScenarioFile<C, Q>,
) -> ScenarioReport
where
    C: Clone + Serialize,
    Q: Clone + Serialize,
    E: DeserializeOwned,
{
    let t0 = Instant::now();
    let mut results = Vec::with_capacity(scenario.steps.len());
    let mut all_ok = true;

    for (index, step) in scenario.steps.iter().enumerate() {
        let step_start = Instant::now();
        let outcome = execute_step::<C, Q, E>(socket_path, index, step).await;
        let elapsed_ms = step_start.elapsed().as_secs_f64() * 1000.0;
        let step_kind = step_kind_name(step).to_owned();
        match outcome {
            Ok(detail) => results.push(ScenarioStepResult {
                index,
                step_kind,
                ok: true,
                elapsed_ms,
                detail: Some(detail),
                error: None,
            }),
            Err(err) => {
                all_ok = false;
                results.push(ScenarioStepResult {
                    index,
                    step_kind,
                    ok: false,
                    elapsed_ms,
                    detail: None,
                    error: Some(err),
                });
                break;
            }
        }
    }

    ScenarioReport {
        name: scenario.name.clone(),
        ok: all_ok,
        steps_executed: results.len(),
        total_elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        results,
    }
}

fn step_kind_name<C, Q>(step: &ScenarioStep<C, Q>) -> &'static str {
    match step {
        ScenarioStep::Dispatch { .. } => "dispatch",
        ScenarioStep::QueryAssert { .. } => "query_assert",
        ScenarioStep::WaitStatus { .. } => "wait_status",
        ScenarioStep::Screenshot { .. } => "screenshot",
        ScenarioStep::ResizeWindow { .. } => "resize_window",
        ScenarioStep::WindowControl { .. } => "window_control",
    }
}

async fn execute_step<C, Q, E>(
    socket_path: &Path,
    index: usize,
    step: &ScenarioStep<C, Q>,
) -> Result<Value, String>
where
    C: Clone + Serialize,
    Q: Clone + Serialize,
    E: DeserializeOwned,
{
    let connect_timeout = Duration::from_secs(2);
    match step {
        ScenarioStep::Dispatch {
            command,
            expected_revision,
            expect_ok,
        } => {
            let mut env = Envelope::new(
                format!("auto-{}-{index}", std::process::id()),
                ClientKind::Automation,
                command.clone(),
            );
            env.expected_revision = *expected_revision;
            let resp: IpcResponse<E> = send_once_timeout(
                socket_path,
                &IpcRequest::<C, Q>::Dispatch { envelope: env },
                connect_timeout,
                Duration::from_secs(5),
            )
            .await?;
            match resp {
                IpcResponse::Command { response } => {
                    let want_ok = expect_ok.unwrap_or(true);
                    if response.ok != want_ok {
                        return Err(format!(
                            "expected command ok={want_ok}, got ok={} ({:?})",
                            response.ok, response.error
                        ));
                    }
                    Ok(serde_json::to_value(response).unwrap_or_default())
                }
                IpcResponse::Error { error } => Err(format!("{}: {}", error.code, error.message)),
                other => Err(format!(
                    "unexpected IPC response variant: {}",
                    variant_label(&other)
                )),
            }
        }
        ScenarioStep::QueryAssert {
            query,
            pointer,
            equals,
        } => {
            let resp: IpcResponse<E> = send_once_timeout(
                socket_path,
                &IpcRequest::<C, Q>::Query {
                    query: query.clone(),
                },
                connect_timeout,
                Duration::from_secs(5),
            )
            .await?;
            match resp {
                IpcResponse::Query { data } => {
                    let actual = if pointer.is_empty() || pointer == "/" {
                        Some(&data)
                    } else {
                        data.pointer(pointer)
                    };
                    let Some(actual) = actual else {
                        return Err(format!(
                            "pointer '{pointer}' missing in query result {data}"
                        ));
                    };
                    if actual != equals {
                        return Err(format!(
                            "assertion failed at '{pointer}': expected {equals}, got {actual}"
                        ));
                    }
                    Ok(serde_json::json!({ "pointer": pointer, "actual": actual }))
                }
                IpcResponse::Error { error } => Err(format!("{}: {}", error.code, error.message)),
                other => Err(format!(
                    "unexpected IPC response variant: {}",
                    variant_label(&other)
                )),
            }
        }
        ScenarioStep::WaitStatus {
            min_revision,
            min_generation,
            require_content_ready,
            require_gui_frame,
            timeout_ms,
        } => {
            let deadline = Instant::now() + Duration::from_millis((*timeout_ms).clamp(50, 30_000));
            loop {
                let resp: IpcResponse<E> = send_once_timeout(
                    socket_path,
                    &IpcRequest::<C, Q>::Status,
                    connect_timeout,
                    Duration::from_secs(2),
                )
                .await?;
                if let IpcResponse::Status { status } = resp {
                    let rev_ok = min_revision.is_none_or(|min| status.revision >= min);
                    let gen_ok = min_generation.is_none_or(|min| status.content_generation >= min);
                    let content_ok = !require_content_ready.unwrap_or(false)
                        || status.readiness.content_ready_ms.is_some();
                    let gui_ok = !require_gui_frame.unwrap_or(false)
                        || status.readiness.gui_frame_ready_ms.is_some();
                    if rev_ok && gen_ok && content_ok && gui_ok {
                        return Ok(serde_json::to_value(status).unwrap_or_default());
                    }
                }
                if Instant::now() >= deadline {
                    return Err(format!("wait_status timed out after {timeout_ms}ms"));
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        ScenarioStep::Screenshot {
            min_revision,
            min_generation,
            output,
            allow_unsupported,
            timeout_ms,
        } => {
            let req = ScreenshotRequest {
                request_id: format!("auto-shot-{}-{index}", std::process::id()),
                target_window: None,
                min_revision: *min_revision,
                min_generation: *min_generation,
                timeout_ms: *timeout_ms,
            };
            let resp: IpcResponse<E> = send_once_timeout(
                socket_path,
                &IpcRequest::<C, Q>::Debug {
                    request: DebugRequest::Screenshot(req),
                },
                connect_timeout,
                Duration::from_millis(timeout_ms.saturating_add(1_000)),
            )
            .await?;
            match resp {
                IpcResponse::Debug {
                    response: DebugResponse::Screenshot(artifact),
                } => {
                    if let Some(dest) = output {
                        let bytes = std::fs::read(&artifact.artifact_path)
                            .map_err(|e| format!("cannot read screenshot artifact: {e}"))?;
                        write_bytes_atomically(&bytes, dest)
                            .map_err(|e| format!("cannot write screenshot output: {e}"))?;
                    }
                    Ok(serde_json::to_value(artifact).unwrap_or_default())
                }
                IpcResponse::Error { error }
                    if *allow_unsupported && error.code == ERR_UNSUPPORTED =>
                {
                    Ok(serde_json::json!({ "unsupported": true, "code": error.code }))
                }
                IpcResponse::Error { error } => Err(format!("{}: {}", error.code, error.message)),
                other => Err(format!(
                    "unexpected IPC response variant: {}",
                    variant_label(&other)
                )),
            }
        }
        ScenarioStep::ResizeWindow {
            width,
            height,
            unit,
            unmaximize,
            allow_below_min,
            allow_unsupported,
            timeout_ms,
        } => {
            let req = WindowResizeRequest {
                request_id: format!("auto-resize-{}-{index}", std::process::id()),
                width: *width,
                height: *height,
                unit: *unit,
                unmaximize: *unmaximize,
                allow_below_min: *allow_below_min,
                timeout_ms: *timeout_ms,
            };
            run_window_debug_step::<C, Q, E>(
                socket_path,
                connect_timeout,
                *timeout_ms,
                *allow_unsupported,
                DebugRequest::ResizeWindow(req),
            )
            .await
        }
        ScenarioStep::WindowControl {
            action,
            activation_token,
            allow_unsupported,
            timeout_ms,
        } => {
            let req = WindowControlRequest {
                request_id: format!("auto-winctl-{}-{index}", std::process::id()),
                action: *action,
                activation_token: activation_token.clone(),
                timeout_ms: *timeout_ms,
            };
            run_window_debug_step::<C, Q, E>(
                socket_path,
                connect_timeout,
                *timeout_ms,
                *allow_unsupported,
                DebugRequest::WindowControl(req),
            )
            .await
        }
    }
}

async fn run_window_debug_step<C, Q, E>(
    socket_path: &Path,
    connect_timeout: Duration,
    timeout_ms: u64,
    allow_unsupported: bool,
    request: DebugRequest,
) -> Result<Value, String>
where
    C: Clone + Serialize,
    Q: Clone + Serialize,
    E: DeserializeOwned,
{
    let resp: IpcResponse<E> = send_once_timeout(
        socket_path,
        &IpcRequest::<C, Q>::Debug { request },
        connect_timeout,
        Duration::from_millis(timeout_ms.saturating_add(1_000)),
    )
    .await?;
    match resp {
        IpcResponse::Debug {
            response: DebugResponse::WindowGeometry(report),
        } => Ok(serde_json::to_value(report).unwrap_or_default()),
        IpcResponse::Error { error } if allow_unsupported && error.code == ERR_UNSUPPORTED => {
            Ok(serde_json::json!({ "unsupported": true, "code": error.code }))
        }
        IpcResponse::Error { error } => Err(format!("{}: {}", error.code, error.message)),
        other => Err(format!(
            "unexpected IPC response variant: {}",
            variant_label(&other)
        )),
    }
}

fn variant_label<E>(resp: &IpcResponse<E>) -> &'static str {
    match resp {
        IpcResponse::Command { .. } => "command",
        IpcResponse::Query { .. } => "query",
        IpcResponse::Status { .. } => "status",
        IpcResponse::Capabilities { .. } => "capabilities",
        IpcResponse::Debug { .. } => "debug",
        IpcResponse::JournalRecords { .. } => "journal_records",
        IpcResponse::QuitAck { .. } => "quit_ack",
        IpcResponse::Event { .. } => "event",
        IpcResponse::Error { .. } => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fw_protocol::{CommandResponse, ProtocolCommand};
    use fw_storage::JournalStage;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum StepCmd {
        Inc,
        Quit,
    }

    impl ProtocolCommand for StepCmd {
        fn command_name(&self) -> &str {
            match self {
                Self::Inc => "inc",
                Self::Quit => "quit",
            }
        }
        fn is_replayable(&self) -> bool {
            !matches!(self, Self::Quit)
        }
    }

    #[test]
    fn replay_skips_non_replayable_and_verifies_outcomes() {
        let records = vec![
            JournalRecord {
                schema_version: 1,
                seq: 1,
                timestamp_ms: 1,
                boot_id: "b".to_owned(),
                app_id: "app".to_owned(),
                instance_id: "demo".to_owned(),
                id: "1".to_owned(),
                source: ClientKind::Cli,
                expected_revision: None,
                idempotency_key: None,
                command_name: "inc".to_owned(),
                stage: JournalStage::Committed,
                revision: 1,
                ok: true,
                replayable: true,
                message: None,
                error: None,
                paths: Vec::new(),
                command: StepCmd::Inc,
            },
            JournalRecord {
                schema_version: 1,
                seq: 2,
                timestamp_ms: 2,
                boot_id: "b".to_owned(),
                app_id: "app".to_owned(),
                instance_id: "demo".to_owned(),
                id: "2".to_owned(),
                source: ClientKind::Cli,
                expected_revision: None,
                idempotency_key: None,
                command_name: "quit".to_owned(),
                stage: JournalStage::Committed,
                revision: 1,
                ok: true,
                replayable: false,
                message: None,
                error: None,
                paths: Vec::new(),
                command: StepCmd::Quit,
            },
        ];

        let mut rev = 0u64;
        let report = replay_journal_records(&records, true, |env| {
            rev += 1;
            CommandResponse::completed(env.id, rev)
        });
        assert_eq!(report.total_records, 2);
        assert_eq!(report.replayed, 1);
        assert_eq!(report.skipped_non_replayable, 1);
        assert_eq!(report.divergences, 0);
        assert_eq!(report.final_revision, 1);
    }

    #[test]
    fn parse_scenario_supports_json_and_jsonl() {
        let jsonl = r#"
        {"step":"dispatch","command":"Inc"}
        {"step":"wait_status","min_revision":1,"timeout_ms":500}
        {"step":"resize_window","width":1200,"height":775,"unit":"px"}
        {"step":"window_control","action":"wake_up"}
        "#;
        let parsed: ScenarioFile<StepCmd, Value> = parse_scenario(jsonl).unwrap();
        assert_eq!(parsed.steps.len(), 4);
    }
}
