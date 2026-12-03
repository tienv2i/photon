//! Isolated Rhai sandbox for `photon_execute` (Code Mode).
//!
//! No filesystem, process, or raw network APIs are exposed inside Rhai — scripts can only
//! communicate with live Photon instances over bounded `fw-ipc` calls (`ClientKind::Mcp`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fw_cli::{next_req_id, parse_window_control_args, parse_window_resize_args};
use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use fw_observe::DebugRequest;
use fw_protocol::{ClientKind, Envelope};
use rhai::packages::{
    BasicArrayPackage, BasicMapPackage, BasicMathPackage, BasicStringPackage, BitFieldPackage,
    CorePackage, LogicPackage, MoreStringPackage, Package,
};
use rhai::serde::{from_dynamic, to_dynamic};
use rhai::{Dynamic, Engine, EvalAltResult, Map};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::discovery::{DiscoveredApp, discover_apps, resolve_target};
use crate::schema::{AppProtocolMeta, SchemaCache, probe_protocol_meta};

pub const MAX_RHAI_OPERATIONS: u64 = 50_000;
pub const MAX_SLEEP_MS: u64 = 5_000;
pub const MAX_EXEC_TIMEOUT_MS: u64 = 60_000;

#[derive(Debug, Clone, Serialize)]
pub struct IpcTraceStep {
    pub app: String,
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecuteOutcome {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub steps: Vec<IpcTraceStep>,
}

#[derive(Clone)]
pub struct SandboxContext {
    pub profile_filter: Option<String>,
    pub sandbox_dir: Option<std::path::PathBuf>,
    pub app_filter: Option<String>,
    pub instance_filter: Option<String>,
    pub default_app: Option<String>,
    pub timeout: Duration,
    pub schema_cache: Arc<Mutex<SchemaCache>>,
    pub trace: Arc<Mutex<Vec<IpcTraceStep>>>,
    pub rt: Handle,
}

impl SandboxContext {
    fn list_apps(&self) -> Vec<DiscoveredApp> {
        discover_apps(
            self.profile_filter.as_deref(),
            self.sandbox_dir.as_deref(),
            self.app_filter.as_deref(),
            self.instance_filter.as_deref(),
        )
    }

    fn resolve(&self, selector: &str) -> Result<DiscoveredApp, Box<EvalAltResult>> {
        let apps = self.list_apps();
        resolve_target(&apps, Some(selector), self.default_app.as_deref()).map_err(|e| {
            Box::new(EvalAltResult::ErrorRuntime(
                Dynamic::from(e),
                rhai::Position::NONE,
            ))
        })
    }

    fn ensure_meta(&self, app: &DiscoveredApp) -> Result<AppProtocolMeta, Box<EvalAltResult>> {
        if let Ok(guard) = self.schema_cache.lock()
            && let Some(meta) = guard.get(&app.app_id)
        {
            return Ok(meta.clone());
        }
        let meta = self
            .rt
            .block_on(probe_protocol_meta(app, self.timeout))
            .map_err(|e| {
                Box::new(EvalAltResult::ErrorRuntime(
                    Dynamic::from(e),
                    rhai::Position::NONE,
                ))
            })?;
        if let Ok(mut guard) = self.schema_cache.lock() {
            guard.insert(meta.clone());
        }
        Ok(meta)
    }

    fn record_step(&self, step: IpcTraceStep) {
        if let Ok(mut guard) = self.trace.lock() {
            guard.push(step);
        }
    }

    fn send_ipc(
        &self,
        app: &DiscoveredApp,
        op_label: &str,
        request_id: Option<String>,
        req: &IpcRequest<Value, Value>,
    ) -> Result<Value, Box<EvalAltResult>> {
        let connect_timeout = Duration::from_secs(2).min(self.timeout);
        let res = self.rt.block_on(send_once_timeout::<Value, Value, Value>(
            &app.socket_path,
            req,
            connect_timeout,
            self.timeout,
        ));
        match res {
            Ok(resp) => {
                let (ok, revision, err_msg) = match &resp {
                    IpcResponse::Command { response } => (
                        response.ok,
                        Some(response.revision),
                        response
                            .error
                            .as_ref()
                            .map(|e| format!("{}: {}", e.code, e.message)),
                    ),
                    IpcResponse::Error { error } => (
                        false,
                        None,
                        Some(format!("{}: {}", error.code, error.message)),
                    ),
                    _ => (true, None, None),
                };
                self.record_step(IpcTraceStep {
                    app: app.target.clone(),
                    op: op_label.to_owned(),
                    request_id,
                    ok,
                    revision,
                    error: err_msg,
                });
                serde_json::to_value(resp).map_err(|e| {
                    Box::new(EvalAltResult::ErrorRuntime(
                        Dynamic::from(e.to_string()),
                        rhai::Position::NONE,
                    ))
                })
            }
            Err(err) => {
                self.record_step(IpcTraceStep {
                    app: app.target.clone(),
                    op: op_label.to_owned(),
                    request_id,
                    ok: false,
                    revision: None,
                    error: Some(err.clone()),
                });
                Err(Box::new(EvalAltResult::ErrorRuntime(
                    Dynamic::from(err),
                    rhai::Position::NONE,
                )))
            }
        }
    }
}

fn json_to_dynamic(val: &Value) -> Result<Dynamic, Box<EvalAltResult>> {
    to_dynamic(val).map_err(|e| {
        Box::new(EvalAltResult::ErrorRuntime(
            Dynamic::from(e.to_string()),
            rhai::Position::NONE,
        ))
    })
}

fn dynamic_to_json(val: Dynamic) -> Result<Value, Box<EvalAltResult>> {
    from_dynamic(&val).map_err(|e| {
        Box::new(EvalAltResult::ErrorRuntime(
            Dynamic::from(e.to_string()),
            rhai::Position::NONE,
        ))
    })
}

pub fn build_sandbox_engine(ctx: SandboxContext) -> Engine {
    let mut engine = Engine::new_raw();

    // Register strictly safe, pure-computation packages (zero filesystem/process/network access).
    CorePackage::new().register_into_engine(&mut engine);
    LogicPackage::new().register_into_engine(&mut engine);
    BitFieldPackage::new().register_into_engine(&mut engine);
    BasicMathPackage::new().register_into_engine(&mut engine);
    BasicArrayPackage::new().register_into_engine(&mut engine);
    BasicMapPackage::new().register_into_engine(&mut engine);
    BasicStringPackage::new().register_into_engine(&mut engine);
    MoreStringPackage::new().register_into_engine(&mut engine);

    engine.set_max_operations(MAX_RHAI_OPERATIONS);
    engine.set_max_call_levels(32);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(512 * 1024);
    engine.set_max_array_size(4096);
    engine.set_max_map_size(4096);

    // apps()
    {
        let c = ctx.clone();
        engine.register_fn("apps", move || -> Result<Dynamic, Box<EvalAltResult>> {
            let list = c.list_apps();
            let v = serde_json::to_value(list).unwrap_or(Value::Array(Vec::new()));
            json_to_dynamic(&v)
        });
    }

    // status(app)
    {
        let c = ctx.clone();
        engine.register_fn(
            "status",
            move |app_sel: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let val = c.send_ipc(&app, "status", None, &IpcRequest::Status)?;
                json_to_dynamic(&val)
            },
        );
    }

    // capabilities(app)
    {
        let c = ctx.clone();
        engine.register_fn(
            "capabilities",
            move |app_sel: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let val = c.send_ipc(&app, "capabilities", None, &IpcRequest::Capabilities)?;
                json_to_dynamic(&val)
            },
        );
    }

    // diagnostics(app)
    {
        let c = ctx.clone();
        engine.register_fn(
            "diagnostics",
            move |app_sel: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let req = IpcRequest::Debug {
                    request: DebugRequest::Inspect,
                };
                let val = c.send_ipc(&app, "diagnostics", None, &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // query(app, target_str)
    {
        let c = ctx.clone();
        engine.register_fn(
            "query",
            move |app_sel: &str, target: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let meta = c.ensure_meta(&app)?;
                let req = IpcRequest::Query {
                    query: json!({ meta.query_tag: target }),
                };
                let val = c.send_ipc(&app, &format!("query:{target}"), None, &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // query(app, query_map)
    {
        let c = ctx.clone();
        engine.register_fn(
            "query",
            move |app_sel: &str, query_map: Map| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let q_val = dynamic_to_json(Dynamic::from_map(query_map))?;
                let req = IpcRequest::Query { query: q_val };
                let val = c.send_ipc(&app, "query:map", None, &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // dispatch(app, cmd_name) — parameterless command
    {
        let c = ctx.clone();
        engine.register_fn(
            "dispatch",
            move |app_sel: &str, cmd_name: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let meta = c.ensure_meta(&app)?;
                let req_id = next_req_id("mcp");
                let env = Envelope::new(
                    req_id.clone(),
                    ClientKind::Mcp,
                    json!({ meta.command_tag: cmd_name }),
                );
                let req = IpcRequest::Dispatch { envelope: env };
                let val = c.send_ipc(&app, &format!("dispatch:{cmd_name}"), Some(req_id), &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // dispatch(app, cmd_name, args_map) — auto-injects command_tag
    {
        let c = ctx.clone();
        engine.register_fn(
            "dispatch",
            move |app_sel: &str,
                  cmd_name: &str,
                  args: Map|
                  -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let meta = c.ensure_meta(&app)?;
                let mut obj = match dynamic_to_json(Dynamic::from_map(args))? {
                    Value::Object(m) => m,
                    other => {
                        return Err(Box::new(EvalAltResult::ErrorRuntime(
                            Dynamic::from(format!("dispatch args must be an object, got {other}")),
                            rhai::Position::NONE,
                        )));
                    }
                };
                obj.insert(meta.command_tag, Value::String(cmd_name.to_owned()));
                let req_id = next_req_id("mcp");
                let env = Envelope::new(req_id.clone(), ClientKind::Mcp, Value::Object(obj));
                let req = IpcRequest::Dispatch { envelope: env };
                let val = c.send_ipc(&app, &format!("dispatch:{cmd_name}"), Some(req_id), &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // dispatch_raw(app, cmd_map)
    {
        let c = ctx.clone();
        engine.register_fn(
            "dispatch_raw",
            move |app_sel: &str, cmd_map: Map| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let cmd_val = dynamic_to_json(Dynamic::from_map(cmd_map))?;
                let req_id = next_req_id("mcp");
                let env = Envelope::new(req_id.clone(), ClientKind::Mcp, cmd_val);
                let req = IpcRequest::Dispatch { envelope: env };
                let val = c.send_ipc(&app, "dispatch_raw", Some(req_id), &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // dispatch_opts(app, cmd_map, opts_map)
    {
        let c = ctx.clone();
        engine.register_fn(
            "dispatch_opts",
            move |app_sel: &str,
                  cmd_map: Map,
                  opts_map: Map|
                  -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let cmd_val = dynamic_to_json(Dynamic::from_map(cmd_map))?;
                let opts_val = dynamic_to_json(Dynamic::from_map(opts_map))?;
                let req_id = next_req_id("mcp");
                let mut env = Envelope::new(req_id.clone(), ClientKind::Mcp, cmd_val);
                env.expected_revision = opts_val.get("expected_revision").and_then(Value::as_u64);
                env.idempotency_key = opts_val
                    .get("idempotency_key")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let req = IpcRequest::Dispatch { envelope: env };
                let val = c.send_ipc(&app, "dispatch_opts", Some(req_id), &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // ui_tree(app)
    {
        let c = ctx.clone();
        engine.register_fn(
            "ui_tree",
            move |app_sel: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let req = IpcRequest::Debug {
                    request: DebugRequest::UiTree {
                        timeout_ms: c.timeout.as_millis() as u64,
                    },
                };
                let val = c.send_ipc(&app, "ui_tree", None, &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // resize_window(app, width, height)
    {
        let c = ctx.clone();
        engine.register_fn(
            "resize_window",
            move |app_sel: &str, width: i64, height: i64| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let req_id = next_req_id("mcp-resize");
                let args = json!({ "width": width, "height": height });
                let debug_req =
                    parse_window_resize_args(req_id.clone(), &args, c.timeout.as_millis() as u64)
                        .map_err(|e| {
                        Box::new(EvalAltResult::ErrorRuntime(
                            Dynamic::from(e),
                            rhai::Position::NONE,
                        ))
                    })?;
                let req = IpcRequest::Debug { request: debug_req };
                let val = c.send_ipc(&app, "resize_window", Some(req_id), &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // window_control(app, action)
    {
        let c = ctx.clone();
        engine.register_fn(
            "window_control",
            move |app_sel: &str, action: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let req_id = next_req_id("mcp-winctl");
                let args = json!({ "action": action });
                let debug_req =
                    parse_window_control_args(req_id.clone(), &args, c.timeout.as_millis() as u64)
                        .map_err(|e| {
                            Box::new(EvalAltResult::ErrorRuntime(
                                Dynamic::from(e),
                                rhai::Position::NONE,
                            ))
                        })?;
                let req = IpcRequest::Debug { request: debug_req };
                let val = c.send_ipc(
                    &app,
                    &format!("window_control:{action}"),
                    Some(req_id),
                    &req,
                )?;
                json_to_dynamic(&val)
            },
        );
    }

    // debug(app, raw_debug_request_map)
    {
        let c = ctx.clone();
        engine.register_fn(
            "debug",
            move |app_sel: &str, req_map: Map| -> Result<Dynamic, Box<EvalAltResult>> {
                let app = c.resolve(app_sel)?;
                let raw_val = dynamic_to_json(Dynamic::from_map(req_map))?;
                let debug_req: DebugRequest = serde_json::from_value(raw_val).map_err(|e| {
                    Box::new(EvalAltResult::ErrorRuntime(
                        Dynamic::from(format!("invalid DebugRequest: {e}")),
                        rhai::Position::NONE,
                    ))
                })?;
                let req = IpcRequest::Debug { request: debug_req };
                let val = c.send_ipc(&app, "debug", None, &req)?;
                json_to_dynamic(&val)
            },
        );
    }

    // sleep_ms(ms) — capped
    engine.register_fn("sleep_ms", |ms: i64| {
        let clamped = ms.clamp(0, MAX_SLEEP_MS as i64) as u64;
        std::thread::sleep(Duration::from_millis(clamped));
    });

    engine
}

pub async fn execute_rhai_script(code: String, ctx: SandboxContext) -> ExecuteOutcome {
    let trace = ctx.trace.clone();
    let join = tokio::task::spawn_blocking(move || {
        let engine = build_sandbox_engine(ctx);
        match engine.eval::<Dynamic>(&code) {
            Ok(dyn_val) => match from_dynamic::<Value>(&dyn_val) {
                Ok(v) => Ok(v),
                Err(e) => Err(format!("failed to serialize Rhai result: {e}")),
            },
            Err(err) => Err(err.to_string()),
        }
    })
    .await;

    let steps = trace.lock().map(|g| g.clone()).unwrap_or_default();

    match join {
        Ok(Ok(result)) => ExecuteOutcome {
            ok: true,
            result: Some(result),
            error: None,
            steps,
        },
        Ok(Err(err)) => ExecuteOutcome {
            ok: false,
            result: None,
            error: Some(err),
            steps,
        },
        Err(join_err) => ExecuteOutcome {
            ok: false,
            result: None,
            error: Some(format!("sandbox task failed: {join_err}")),
            steps,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sandbox_runs_pure_rhai_and_blocks_infinite_loops() {
        let ctx = SandboxContext {
            profile_filter: Some("sandbox".to_owned()),
            sandbox_dir: Some(std::env::temp_dir().join("fw-mcp-nonexistent-test")),
            app_filter: None,
            instance_filter: None,
            default_app: None,
            timeout: Duration::from_secs(2),
            schema_cache: Arc::new(Mutex::new(SchemaCache::default())),
            trace: Arc::new(Mutex::new(Vec::new())),
            rt: Handle::current(),
        };

        let ok_res = execute_rhai_script(
            "let sum = 0; for i in 1..=5 { sum += i; } sum".to_owned(),
            ctx.clone(),
        )
        .await;
        assert!(ok_res.ok, "unexpected error: {:?}", ok_res.error);
        assert_eq!(ok_res.result, Some(json!(15)));

        let loop_res = execute_rhai_script("loop { }".to_owned(), ctx).await;
        assert!(!loop_res.ok);
        assert!(
            loop_res
                .error
                .unwrap_or_default()
                .contains("Too many operations")
        );
    }
}
