//! Unified L1 Code Mode MCP Gateway (`photon-mcp`) for Photon Image Suite.
//!
//! Exposes a fixed 3-tool Code Mode surface (`photon_search`, `photon_execute`,
//! `photon_screenshot`) backed by dynamic `fw-shell` instance discovery, `fw-ipc`
//! protocol probing, and an isolated Rhai sandbox. Zero L2/L3, GUI, or decoder deps.

pub mod discovery;
pub mod sandbox;
pub mod schema;
pub mod screenshot;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fw_cli::{McpServerConfig, McpToolDef, mcp_text_result, serve_mcp_stdio};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::discovery::{discover_apps, resolve_target};
use crate::sandbox::{ExecuteOutcome, MAX_EXEC_TIMEOUT_MS, SandboxContext, execute_rhai_script};
use crate::schema::{SchemaCache, discover_plugins, filter_entries, probe_protocol_meta};
use crate::screenshot::capture_screenshot_mcp;

#[derive(Debug, Clone)]
pub struct McpGatewayConfig {
    pub profile: Option<String>,
    pub sandbox_dir: Option<PathBuf>,
    pub app: Option<String>,
    pub instance: Option<String>,
    pub timeout_ms: u64,
}

impl Default for McpGatewayConfig {
    fn default() -> Self {
        Self {
            profile: None,
            sandbox_dir: None,
            app: None,
            instance: None,
            timeout_ms: 5_000,
        }
    }
}

pub fn code_mode_tools() -> Vec<McpToolDef> {
    vec![
        McpToolDef {
            name: "photon_search".to_owned(),
            description: concat!(
                "Discover live Photon apps (viewer, manager, editor, or any newly created app) ",
                "and search their command/query JSON schemas or plugin manifests on demand."
            )
            .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional keyword to filter commands, queries, or plugins (e.g. 'mask', 'export', 'zoom', 'ocr')."
                    },
                    "app": {
                        "type": "string",
                        "description": "Optional app alias or selector (e.g. 'viewer', 'manager', 'editor', 'viewer:demo')."
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["all", "apps", "commands", "queries", "plugins"],
                        "default": "all"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20
                    }
                }
            }),
        },
        McpToolDef {
            name: "photon_execute".to_owned(),
            description: concat!(
                "Execute a multi-step Rhai script inside an isolated sandbox with typed IPC bindings to live Photon apps. ",
                "Available functions: apps(), status(app), capabilities(app), diagnostics(app), ",
                "query(app, target_or_map), dispatch(app, cmd_name), dispatch(app, cmd_name, args_map), ",
                "dispatch_raw(app, cmd_map), dispatch_opts(app, cmd_map, opts_map), ",
                "ui_tree(app), resize_window(app, w, h), window_control(app, action), debug(app, req_map), sleep_ms(ms). ",
                "Use photon_search first to discover exact command/query names and argument schemas."
            )
            .to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["code"],
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "Rhai script to run. Example: `let r = dispatch(\"viewer\", \"next\"); query(\"viewer\", \"state\")`"
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": 500,
                        "maximum": 60000
                    }
                }
            }),
        },
        McpToolDef {
            name: "photon_screenshot".to_owned(),
            description: "Capture a real GUI framebuffer screenshot from a live Photon app and return PNG image content + metadata.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "app": {
                        "type": "string",
                        "description": "Target app alias or selector (e.g. 'viewer', 'manager', 'editor', 'viewer:demo'). Optional if only one app is live."
                    },
                    "min_revision": { "type": "integer" },
                    "min_generation": { "type": "integer" },
                    "wait_thumbnails": { "type": "boolean" },
                    "include_image": { "type": "boolean", "default": true },
                    "timeout_ms": { "type": "integer" }
                }
            }),
        },
    ]
}

pub async fn run_mcp_gateway(cfg: McpGatewayConfig) -> Result<(), String> {
    let server_cfg = McpServerConfig {
        server_name: "photon-mcp".to_owned(),
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let tools = code_mode_tools();
    let schema_cache = Arc::new(Mutex::new(SchemaCache::default()));

    serve_mcp_stdio(server_cfg, tools, move |name, args| {
        let cfg = cfg.clone();
        let schema_cache = schema_cache.clone();
        async move { handle_gateway_tool_call(&name, &args, &cfg, schema_cache).await }
    })
    .await
}

pub async fn handle_gateway_tool_call(
    name: &str,
    args: &Value,
    cfg: &McpGatewayConfig,
    schema_cache: Arc<Mutex<SchemaCache>>,
) -> Value {
    match name {
        "photon_search" => handle_search(args, cfg, schema_cache).await,
        "photon_execute" => handle_execute(args, cfg, schema_cache).await,
        "photon_screenshot" => handle_screenshot(args, cfg).await,
        other => mcp_text_result(format!("unknown MCP tool: {other}"), true),
    }
}

async fn handle_search(
    args: &Value,
    cfg: &McpGatewayConfig,
    schema_cache: Arc<Mutex<SchemaCache>>,
) -> Value {
    let query = args.get("query").and_then(Value::as_str);
    let app_sel = args
        .get("app")
        .and_then(Value::as_str)
        .or(cfg.app.as_deref());
    let scope = args.get("scope").and_then(Value::as_str).unwrap_or("all");
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 100) as usize;

    let apps = discover_apps(
        cfg.profile.as_deref(),
        cfg.sandbox_dir.as_deref(),
        app_sel,
        cfg.instance.as_deref(),
    );

    let mut payload = serde_json::Map::new();
    payload.insert(
        "apps".to_owned(),
        serde_json::to_value(&apps).unwrap_or(Value::Null),
    );

    let want_commands = matches!(scope, "all" | "commands");
    let want_queries = matches!(scope, "all" | "queries");
    let want_plugins = matches!(scope, "all" | "plugins");

    if want_commands || want_queries {
        let mut catalog = serde_json::Map::new();
        let timeout = Duration::from_millis(cfg.timeout_ms);
        for app in &apps {
            let cached = schema_cache
                .lock()
                .ok()
                .and_then(|g| g.get(&app.app_id).cloned());
            let meta = match cached {
                Some(m) => Ok(m),
                None => match probe_protocol_meta(app, timeout).await {
                    Ok(m) => {
                        if let Ok(mut g) = schema_cache.lock() {
                            g.insert(m.clone());
                        }
                        Ok(m)
                    }
                    Err(e) => Err(e),
                },
            };
            match meta {
                Ok(m) => {
                    let mut entry = serde_json::Map::new();
                    entry.insert("command_tag".to_owned(), Value::String(m.command_tag));
                    entry.insert("query_tag".to_owned(), Value::String(m.query_tag));
                    entry.insert("capabilities".to_owned(), m.capabilities);
                    if want_commands {
                        let cmds = filter_entries(&m.commands, query, limit);
                        entry.insert(
                            "commands".to_owned(),
                            serde_json::to_value(cmds).unwrap_or(Value::Null),
                        );
                        entry.insert(
                            "total_commands".to_owned(),
                            Value::from(m.commands.len() as u64),
                        );
                    }
                    if want_queries {
                        let qrys = filter_entries(&m.queries, query, limit);
                        entry.insert(
                            "queries".to_owned(),
                            serde_json::to_value(qrys).unwrap_or(Value::Null),
                        );
                        entry.insert(
                            "total_queries".to_owned(),
                            Value::from(m.queries.len() as u64),
                        );
                    }
                    catalog.insert(app.target.clone(), Value::Object(entry));
                }
                Err(err) => {
                    catalog.insert(app.target.clone(), json!({ "error": err }));
                }
            }
        }
        payload.insert("schemas".to_owned(), Value::Object(catalog));
    }

    if want_plugins {
        let plugins = discover_plugins(cfg.profile.as_deref(), query, app_sel);
        payload.insert(
            "plugins".to_owned(),
            serde_json::to_value(plugins).unwrap_or(Value::Null),
        );
    }

    let text = serde_json::to_string_pretty(&Value::Object(payload)).unwrap_or_default();
    mcp_text_result(text, false)
}

async fn handle_execute(
    args: &Value,
    cfg: &McpGatewayConfig,
    schema_cache: Arc<Mutex<SchemaCache>>,
) -> Value {
    let Some(code) = args.get("code").and_then(Value::as_str) else {
        return mcp_text_result("missing required 'code' string".to_owned(), true);
    };
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(cfg.timeout_ms)
        .clamp(500, MAX_EXEC_TIMEOUT_MS);

    let ctx = SandboxContext {
        profile_filter: cfg.profile.clone(),
        sandbox_dir: cfg.sandbox_dir.clone(),
        app_filter: None,
        instance_filter: cfg.instance.clone(),
        default_app: cfg.app.clone(),
        timeout: Duration::from_millis(timeout_ms),
        schema_cache,
        trace: Arc::new(Mutex::new(Vec::new())),
        rt: Handle::current(),
    };

    let outcome: ExecuteOutcome = execute_rhai_script(code.to_owned(), ctx).await;
    let is_error = !outcome.ok;
    let text = serde_json::to_string_pretty(&outcome).unwrap_or_default();
    mcp_text_result(text, is_error)
}

async fn handle_screenshot(args: &Value, cfg: &McpGatewayConfig) -> Value {
    let selector = args.get("app").and_then(Value::as_str);
    let apps = discover_apps(
        cfg.profile.as_deref(),
        cfg.sandbox_dir.as_deref(),
        None,
        cfg.instance.as_deref(),
    );
    match resolve_target(&apps, selector, cfg.app.as_deref()) {
        Ok(app) => capture_screenshot_mcp(&app, args, cfg.timeout_ms).await,
        Err(err) => mcp_text_result(err, true),
    }
}
