//! Lightweight CLI & MCP stdio controller (`photon-image-editorctl`) for
//! controlling `photon-image-editor` (GUI) or `photon-image-editor-headless`,
//! plus offline management of Editor's independent `config.json`.
//!
//! Zero GUI, image decoder, or actor runtime dependencies.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use comp_open::{
    SUPPORTED_IMAGE_SPECS, all_supported_extensions, editor_export_extensions,
    editor_open_extensions,
};
use editor_protocol::{
    BlendMode, DocumentId, EDITOR_APP_ID_BASE, EDITOR_APP_SLUG, EDITOR_DISPLAY_NAME,
    EDITOR_ENV_PREFIX, EditorCommand, EditorConfig, EditorEvent, EditorQuery, EditorTool, LayerId,
};
use fw_automation::{parse_scenario, run_scenario_over_ipc};
use fw_cli::{
    McpServerConfig, McpToolDef, mcp_ipc_result, mcp_text_result, next_req_id,
    parse_window_control_args, parse_window_resize_args, print_ipc_response, print_json,
    serve_mcp_stdio, window_control_tool_def, window_resize_tool_def,
};
use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use fw_observe::{
    DebugRequest, DebugResponse, GuiActionRequest, ResizeUnit, ScreenshotRequest,
    WindowControlAction, WindowControlRequest, WindowResizeRequest,
};
use fw_protocol::{ClientKind, Envelope, PROTOCOL_VERSION, ProtocolError};
use fw_storage::{
    AppBranding, AppIdentity, AppPaths, Profile, load_json_or_recover, write_bytes_atomically,
    write_json_atomically,
};
use serde_json::{Value, json};

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-editorctl",
    version,
    about = "CLI & MCP controller for Photon Image Editor"
)]
struct Cli {
    #[arg(long)]
    profile: Option<String>,

    #[arg(long)]
    sandbox_dir: Option<PathBuf>,

    #[arg(long, default_value = "default")]
    instance: String,

    #[arg(long, default_value_t = 5_000)]
    timeout_ms: u64,

    #[arg(long)]
    expected_revision: Option<u64>,

    #[arg(long)]
    idempotency_key: Option<String>,

    #[arg(long)]
    pretty: bool,

    #[command(subcommand)]
    command: SubCmd,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum QueryTarget {
    State,
    NormalizedState,
    Schema,
    Config,
    Diagnostics,
    SupportedFormats,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTool {
    Move,
    Hand,
    Zoom,
    SelectRect,
    Crop,
    Brush,
    Eraser,
    Gradient,
    Eyedropper,
    Text,
    Shape,
}

impl From<CliTool> for EditorTool {
    fn from(v: CliTool) -> Self {
        match v {
            CliTool::Move => Self::Move,
            CliTool::Hand => Self::Hand,
            CliTool::Zoom => Self::Zoom,
            CliTool::SelectRect => Self::SelectRect,
            CliTool::Crop => Self::Crop,
            CliTool::Brush => Self::Brush,
            CliTool::Eraser => Self::Eraser,
            CliTool::Gradient => Self::Gradient,
            CliTool::Eyedropper => Self::Eyedropper,
            CliTool::Text => Self::Text,
            CliTool::Shape => Self::Shape,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliBlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}

impl From<CliBlendMode> for BlendMode {
    fn from(v: CliBlendMode) -> Self {
        match v {
            CliBlendMode::Normal => Self::Normal,
            CliBlendMode::Multiply => Self::Multiply,
            CliBlendMode::Screen => Self::Screen,
            CliBlendMode::Overlay => Self::Overlay,
            CliBlendMode::Darken => Self::Darken,
            CliBlendMode::Lighten => Self::Lighten,
            CliBlendMode::Difference => Self::Difference,
        }
    }
}

#[derive(Debug, Subcommand)]
enum JournalSub {
    Export {
        #[arg(long)]
        output: Option<PathBuf>,
    },
    Replay {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        stop_on_error: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigSub {
    Path,
    Show {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    Init {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    Validate {
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliResizeUnit {
    Px,
    Pt,
}

#[derive(Debug, Subcommand)]
enum DebugSub {
    Screenshot {
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        min_revision: Option<u64>,
        #[arg(long)]
        min_generation: Option<u64>,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    UiTree {
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    UiAction {
        #[arg(long)]
        target: String,
        #[arg(long, default_value = "click")]
        action: String,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    Resize {
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum, default_value_t = CliResizeUnit::Px)]
        unit: CliResizeUnit,
        #[arg(long, default_value_t = true, action = ArgAction::Set)]
        unmaximize: bool,
        #[arg(long)]
        allow_below_min: bool,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    WakeUp {
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    Restore {
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    Unmaximize {
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
}

#[derive(Debug, Subcommand)]
enum SubCmd {
    Status,
    Diagnostics,
    Query {
        #[arg(value_enum)]
        target: QueryTarget,
    },
    NewDoc {
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
    },
    CloseDoc {
        doc_id: u64,
    },
    SelectDoc {
        doc_id: u64,
    },
    Open {
        path: String,
    },
    ImportLayer {
        path: String,
    },
    Save {
        #[arg(long)]
        path: Option<String>,
    },
    Export {
        path: String,
        #[arg(long)]
        confirm_flatten: bool,
        #[arg(long)]
        quality: Option<u8>,
    },
    AddLayer {
        #[arg(long)]
        name: Option<String>,
    },
    DeleteLayer {
        layer_id: u64,
    },
    DuplicateLayer {
        layer_id: u64,
    },
    RenameLayer {
        layer_id: u64,
        name: String,
    },
    ReorderLayer {
        layer_id: u64,
        new_index: usize,
    },
    SelectLayers {
        layer_ids: Vec<u64>,
        #[arg(long)]
        active: Option<u64>,
    },
    SetVisibility {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        visible: bool,
    },
    SetLocked {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        locked: bool,
    },
    SetAlphaLock {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        alpha_lock: bool,
    },
    SetOpacity {
        layer_id: u64,
        opacity: f32,
        #[arg(long)]
        gesture_id: Option<String>,
    },
    SetBlendMode {
        layer_id: u64,
        #[arg(value_enum)]
        blend_mode: CliBlendMode,
    },
    MoveLayer {
        layer_id: u64,
        #[arg(allow_hyphen_values = true)]
        offset_x: i32,
        #[arg(allow_hyphen_values = true)]
        offset_y: i32,
        #[arg(long)]
        gesture_id: Option<String>,
    },
    AddMask {
        layer_id: u64,
    },
    RemoveMask {
        layer_id: u64,
    },
    SetMaskEnabled {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        enabled: bool,
    },
    SetClipped {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        clipped: bool,
    },
    SetTool {
        #[arg(value_enum)]
        tool: CliTool,
    },
    Undo,
    Redo,
    JumpHistory {
        index: usize,
    },
    ToggleRulers,
    ToggleGuides,
    ToggleGrid,
    Focus,
    Config {
        #[command(subcommand)]
        sub: ConfigSub,
    },
    Debug {
        #[command(subcommand)]
        sub: DebugSub,
    },
    Journal {
        #[command(subcommand)]
        sub: Option<JournalSub>,
    },
    RunScenario {
        file: PathBuf,
    },
    Shutdown,
    Mcp,
}

fn editor_branding() -> AppBranding {
    AppBranding::simple(
        EDITOR_APP_SLUG,
        EDITOR_APP_ID_BASE,
        EDITOR_DISPLAY_NAME,
        EDITOR_ENV_PREFIX,
    )
}

fn resolve_paths(cli: &Cli) -> Result<AppPaths, String> {
    let branding = editor_branding();
    let profile = Profile::resolve(
        cli.profile.as_deref(),
        cli.sandbox_dir.clone(),
        &branding.env_prefix,
    )?;
    let identity = AppIdentity::new(
        branding,
        profile,
        Some(&cli.instance),
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
    )?;
    Ok(AppPaths::for_identity(&identity))
}

fn resolve_config_path(paths: &AppPaths, explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(env_cfg) = std::env::var(format!("{EDITOR_ENV_PREFIX}_CONFIG"))
        && !env_cfg.trim().is_empty()
    {
        return PathBuf::from(env_cfg);
    }
    let inst_cfg = paths.config_file();
    if inst_cfg.is_file() {
        return inst_cfg;
    }
    paths.shared_app_config_file()
}

fn send_ipc(
    rt: &tokio::runtime::Runtime,
    socket: &Path,
    timeout: Duration,
    req: &IpcRequest<EditorCommand, EditorQuery>,
) -> Result<IpcResponse<EditorEvent>, String> {
    rt.block_on(send_once_timeout(
        socket,
        req,
        Duration::from_secs(2),
        timeout,
    ))
}

fn dispatch_command(
    rt: &tokio::runtime::Runtime,
    socket: &Path,
    timeout: Duration,
    expected_revision: Option<u64>,
    idempotency_key: Option<String>,
    pretty: bool,
    cmd: EditorCommand,
) -> ExitCode {
    let mut env = Envelope::new(next_req_id("cli"), ClientKind::Cli, cmd);
    env.expected_revision = expected_revision;
    env.idempotency_key = idempotency_key;
    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Dispatch { envelope: env };
    match send_ipc(rt, socket, timeout, &req) {
        Ok(resp) => {
            let _ = print_ipc_response(&resp, pretty);
            match resp {
                IpcResponse::Command { response } if response.ok => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            }
        }
        Err(err) => {
            print_json(&json!({ "ok": false, "error": err }), pretty);
            ExitCode::FAILURE
        }
    }
}

fn handle_config_sub(paths: &AppPaths, sub: ConfigSub, pretty: bool) -> ExitCode {
    match sub {
        ConfigSub::Path => {
            let p = resolve_config_path(paths, None);
            print_json(&json!({ "path": p.to_string_lossy() }), pretty);
            ExitCode::SUCCESS
        }
        ConfigSub::Show { file } => {
            let p = resolve_config_path(paths, file.as_deref());
            let (cfg, _) = load_json_or_recover(
                &p,
                "editor_config",
                |loaded: EditorConfig| (loaded.sanitized(), false),
                EditorConfig::default,
            );
            print_json(
                &json!({ "path": p.to_string_lossy(), "config": cfg }),
                pretty,
            );
            ExitCode::SUCCESS
        }
        ConfigSub::Init { file, force } => {
            let p = resolve_config_path(paths, file.as_deref());
            if p.exists() && !force {
                print_json(
                    &json!({ "ok": false, "error": format!("config already exists at {}", p.display()) }),
                    pretty,
                );
                return ExitCode::FAILURE;
            }
            let cfg = EditorConfig::default();
            match write_json_atomically(&cfg, &p) {
                Ok(()) => {
                    print_json(&json!({ "ok": true, "path": p.to_string_lossy() }), pretty);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        ConfigSub::Validate { file } => {
            let p = resolve_config_path(paths, file.as_deref());
            let Ok(raw) = std::fs::read_to_string(&p) else {
                print_json(
                    &json!({ "ok": false, "error": format!("cannot read {}", p.display()) }),
                    pretty,
                );
                return ExitCode::FAILURE;
            };
            match serde_json::from_str::<EditorConfig>(&raw) {
                Ok(parsed) => {
                    let clean = parsed.clone().sanitized();
                    print_json(
                        &json!({
                            "ok": true,
                            "path": p.to_string_lossy(),
                            "sanitized_changed": clean != parsed,
                        }),
                        pretty,
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn handle_debug_sub(
    rt: &tokio::runtime::Runtime,
    socket: &Path,
    timeout: Duration,
    sub: DebugSub,
    pretty: bool,
) -> ExitCode {
    let (debug_req, output_path) = match sub {
        DebugSub::Screenshot {
            output,
            min_revision,
            min_generation,
            timeout_ms,
        } => (
            DebugRequest::Screenshot(ScreenshotRequest {
                request_id: next_req_id("shot"),
                target_window: None,
                min_revision,
                min_generation,
                timeout_ms: timeout_ms.unwrap_or(4000),
            }),
            output,
        ),
        DebugSub::UiTree { timeout_ms } => (
            DebugRequest::UiTree {
                timeout_ms: timeout_ms.unwrap_or(3000),
            },
            None,
        ),
        DebugSub::UiAction {
            target,
            action,
            timeout_ms,
        } => (
            DebugRequest::GuiAction(GuiActionRequest {
                request_id: next_req_id("act"),
                target_id: target,
                action,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::Resize {
            width,
            height,
            unit,
            unmaximize,
            allow_below_min,
            timeout_ms,
        } => (
            DebugRequest::ResizeWindow(WindowResizeRequest {
                request_id: next_req_id("resize"),
                width,
                height,
                unit: match unit {
                    CliResizeUnit::Px => ResizeUnit::Px,
                    CliResizeUnit::Pt => ResizeUnit::Pt,
                },
                unmaximize,
                allow_below_min,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::WakeUp { token, timeout_ms } => (
            DebugRequest::WindowControl(WindowControlRequest {
                request_id: next_req_id("wake"),
                action: WindowControlAction::WakeUp,
                activation_token: token,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::Restore { timeout_ms } => (
            DebugRequest::WindowControl(WindowControlRequest {
                request_id: next_req_id("restore"),
                action: WindowControlAction::Restore,
                activation_token: None,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::Unmaximize { timeout_ms } => (
            DebugRequest::WindowControl(WindowControlRequest {
                request_id: next_req_id("unmax"),
                action: WindowControlAction::Unmaximize,
                activation_token: None,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
    };
    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Debug { request: debug_req };
    match send_ipc(rt, socket, timeout, &req) {
        Ok(IpcResponse::Debug {
            response: DebugResponse::Screenshot(art),
        }) => {
            if let Some(out) = output_path
                && let Ok(bytes) = std::fs::read(&art.artifact_path)
                && let Err(err) = write_bytes_atomically(&bytes, &out)
            {
                print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                return ExitCode::FAILURE;
            }
            print_json(
                &json!({
                    "ok": true,
                    "width": art.width,
                    "height": art.height,
                    "rendered_revision": art.rendered_revision,
                    "rendered_generation": art.rendered_generation,
                    "artifact_path": art.artifact_path,
                    "byte_len": art.byte_len,
                }),
                pretty,
            );
            ExitCode::SUCCESS
        }
        Ok(resp) => {
            let _ = print_ipc_response(&resp, pretty);
            if matches!(resp, IpcResponse::Error { .. }) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            print_json(&json!({ "ok": false, "error": err }), pretty);
            ExitCode::FAILURE
        }
    }
}

fn run_mcp(rt: &tokio::runtime::Runtime, socket: PathBuf, timeout: Duration) -> ExitCode {
    let tools = vec![
        McpToolDef {
            name: "editor_status".to_owned(),
            description: "Query live status and readiness of Photon Image Editor".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "editor_state".to_owned(),
            description: "Query current EditorState (open documents, layers, active tool)"
                .to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "editor_diagnostics".to_owned(),
            description: "Query Editor tile/memory/compositor diagnostics".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "editor_dispatch".to_owned(),
            description: "Dispatch a typed EditorCommand JSON object".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "command": { "type": "object" } },
                "required": ["command"]
            }),
        },
        window_resize_tool_def("editor_resize_window"),
        window_control_tool_def("editor_window_control"),
    ];

    let cfg = McpServerConfig {
        server_name: "photon-image-editorctl".to_owned(),
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
    };

    let _ = rt.block_on(serve_mcp_stdio(cfg, tools, move |name, args: Value| {
        let socket = socket.clone();
        async move {
            match name.as_str() {
                "editor_status" => {
                    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Status;
                    let resp: Result<IpcResponse<EditorEvent>, String> =
                        send_once_timeout(&socket, &req, Duration::from_secs(2), timeout).await;
                    mcp_ipc_result(resp)
                }
                "editor_state" => {
                    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Query {
                        query: EditorQuery::State,
                    };
                    let resp: Result<IpcResponse<EditorEvent>, String> =
                        send_once_timeout(&socket, &req, Duration::from_secs(2), timeout).await;
                    mcp_ipc_result(resp)
                }
                "editor_diagnostics" => {
                    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Query {
                        query: EditorQuery::Diagnostics,
                    };
                    let resp: Result<IpcResponse<EditorEvent>, String> =
                        send_once_timeout(&socket, &req, Duration::from_secs(2), timeout).await;
                    mcp_ipc_result(resp)
                }
                "editor_dispatch" => {
                    let Some(raw_cmd) = args.get("command").cloned() else {
                        return mcp_text_result(
                            json!({ "error": ProtocolError::new("invalid_args", "missing 'command'") })
                                .to_string(),
                            true,
                        );
                    };
                    match serde_json::from_value::<EditorCommand>(raw_cmd) {
                        Ok(cmd) => {
                            let env = Envelope::new(next_req_id("mcp"), ClientKind::Mcp, cmd);
                            let req: IpcRequest<EditorCommand, EditorQuery> =
                                IpcRequest::Dispatch { envelope: env };
                            let resp: Result<IpcResponse<EditorEvent>, String> =
                                send_once_timeout(&socket, &req, Duration::from_secs(2), timeout)
                                    .await;
                            mcp_ipc_result(resp)
                        }
                        Err(err) => mcp_text_result(
                            json!({ "error": ProtocolError::new("invalid_command", err.to_string()) })
                                .to_string(),
                            true,
                        ),
                    }
                }
                "editor_resize_window" => {
                    match parse_window_resize_args(
                        next_req_id("mcp-resize"),
                        &args,
                        timeout.as_millis() as u64,
                    ) {
                        Ok(debug_req) => {
                            let req: IpcRequest<EditorCommand, EditorQuery> =
                                IpcRequest::Debug { request: debug_req };
                            let resp: Result<IpcResponse<EditorEvent>, String> =
                                send_once_timeout(&socket, &req, Duration::from_secs(2), timeout)
                                    .await;
                            mcp_ipc_result(resp)
                        }
                        Err(err) => mcp_text_result(err, true),
                    }
                }
                "editor_window_control" => {
                    match parse_window_control_args(
                        next_req_id("mcp-winctl"),
                        &args,
                        timeout.as_millis() as u64,
                    ) {
                        Ok(debug_req) => {
                            let req: IpcRequest<EditorCommand, EditorQuery> =
                                IpcRequest::Debug { request: debug_req };
                            let resp: Result<IpcResponse<EditorEvent>, String> =
                                send_once_timeout(&socket, &req, Duration::from_secs(2), timeout)
                                    .await;
                            mcp_ipc_result(resp)
                        }
                        Err(err) => mcp_text_result(err, true),
                    }
                }
                _ => mcp_text_result(format!("unknown tool '{name}'"), true),
            }
        }
    }));

    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = match resolve_paths(&cli) {
        Ok(p) => p,
        Err(err) => {
            print_json(&json!({ "ok": false, "error": err }), cli.pretty);
            return ExitCode::FAILURE;
        }
    };

    if let SubCmd::Config { sub } = cli.command {
        return handle_config_sub(&paths, sub, cli.pretty);
    }

    if let SubCmd::Query {
        target: QueryTarget::SupportedFormats,
    } = cli.command
    {
        print_json(
            &json!({
                "extensions": all_supported_extensions(),
                "open_extensions": editor_open_extensions(),
                "export_extensions": editor_export_extensions(),
                "count": SUPPORTED_IMAGE_SPECS.len(),
                "native_project": ["ora"],
                "layered_import": ["ora", "psd"],
            }),
            cli.pretty,
        );
        return ExitCode::SUCCESS;
    }

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            print_json(
                &json!({ "ok": false, "error": err.to_string() }),
                cli.pretty,
            );
            return ExitCode::FAILURE;
        }
    };

    let socket = paths.socket_path.clone();
    let timeout = Duration::from_millis(cli.timeout_ms);
    let expected_revision = cli.expected_revision;
    let idempotency_key = cli.idempotency_key.clone();
    let pretty = cli.pretty;
    let dispatch = |cmd: EditorCommand| {
        dispatch_command(
            &rt,
            &socket,
            timeout,
            expected_revision,
            idempotency_key.clone(),
            pretty,
            cmd,
        )
    };

    match cli.command {
        SubCmd::Config { .. } => unreachable!(),
        SubCmd::Mcp => run_mcp(&rt, socket, timeout),
        SubCmd::Status => match send_ipc(&rt, &socket, timeout, &IpcRequest::Status) {
            Ok(resp) => {
                let _ = print_ipc_response(&resp, cli.pretty);
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::Diagnostics => match send_ipc(
            &rt,
            &socket,
            timeout,
            &IpcRequest::Debug {
                request: DebugRequest::Inspect,
            },
        ) {
            Ok(resp) => {
                let _ = print_ipc_response(&resp, cli.pretty);
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::Query { target } => {
            let query = match target {
                QueryTarget::State => EditorQuery::State,
                QueryTarget::NormalizedState => EditorQuery::NormalizedState,
                QueryTarget::Schema => EditorQuery::Schema,
                QueryTarget::Config => EditorQuery::Config,
                QueryTarget::Diagnostics => EditorQuery::Diagnostics,
                QueryTarget::SupportedFormats => EditorQuery::SupportedFormats,
            };
            match send_ipc(&rt, &socket, timeout, &IpcRequest::Query { query }) {
                Ok(resp) => {
                    let _ = print_ipc_response(&resp, cli.pretty);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::NewDoc {
            title,
            width,
            height,
        } => dispatch(EditorCommand::NewDocument {
            title,
            width,
            height,
        }),
        SubCmd::CloseDoc { doc_id } => dispatch(EditorCommand::CloseDocument {
            doc_id: DocumentId(doc_id),
        }),
        SubCmd::SelectDoc { doc_id } => dispatch(EditorCommand::SelectDocument {
            doc_id: DocumentId(doc_id),
        }),
        SubCmd::Open { path } => dispatch(EditorCommand::OpenFile { path }),
        SubCmd::ImportLayer { path } => dispatch(EditorCommand::ImportLayer { path }),
        SubCmd::Save { path } => dispatch(EditorCommand::SaveDocument { path }),
        SubCmd::Export {
            path,
            confirm_flatten,
            quality,
        } => dispatch(EditorCommand::ExportDocument {
            path,
            confirm_flatten,
            quality,
        }),
        SubCmd::AddLayer { name } => dispatch(EditorCommand::AddEmptyLayer { name }),
        SubCmd::DeleteLayer { layer_id } => dispatch(EditorCommand::DeleteLayer {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::DuplicateLayer { layer_id } => dispatch(EditorCommand::DuplicateLayer {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::RenameLayer { layer_id, name } => dispatch(EditorCommand::RenameLayer {
            layer_id: LayerId(layer_id),
            name,
        }),
        SubCmd::ReorderLayer {
            layer_id,
            new_index,
        } => dispatch(EditorCommand::ReorderLayer {
            layer_id: LayerId(layer_id),
            new_index,
        }),
        SubCmd::SelectLayers { layer_ids, active } => dispatch(EditorCommand::SelectLayers {
            layer_ids: layer_ids.into_iter().map(LayerId).collect(),
            active_layer_id: active.map(LayerId),
        }),
        SubCmd::SetVisibility { layer_id, visible } => {
            dispatch(EditorCommand::SetLayerVisibility {
                layer_id: LayerId(layer_id),
                visible,
            })
        }
        SubCmd::SetLocked { layer_id, locked } => dispatch(EditorCommand::SetLayerLocked {
            layer_id: LayerId(layer_id),
            locked,
        }),
        SubCmd::SetAlphaLock {
            layer_id,
            alpha_lock,
        } => dispatch(EditorCommand::SetLayerAlphaLock {
            layer_id: LayerId(layer_id),
            alpha_lock,
        }),
        SubCmd::SetOpacity {
            layer_id,
            opacity,
            gesture_id,
        } => dispatch(EditorCommand::SetLayerOpacity {
            layer_id: LayerId(layer_id),
            opacity,
            gesture_id,
        }),
        SubCmd::SetBlendMode {
            layer_id,
            blend_mode,
        } => dispatch(EditorCommand::SetLayerBlendMode {
            layer_id: LayerId(layer_id),
            blend_mode: blend_mode.into(),
        }),
        SubCmd::MoveLayer {
            layer_id,
            offset_x,
            offset_y,
            gesture_id,
        } => dispatch(EditorCommand::MoveLayer {
            layer_id: LayerId(layer_id),
            offset_x,
            offset_y,
            gesture_id,
        }),
        SubCmd::AddMask { layer_id } => dispatch(EditorCommand::AddLayerMask {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::RemoveMask { layer_id } => dispatch(EditorCommand::RemoveLayerMask {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::SetMaskEnabled { layer_id, enabled } => {
            dispatch(EditorCommand::SetLayerMaskEnabled {
                layer_id: LayerId(layer_id),
                enabled,
            })
        }
        SubCmd::SetClipped { layer_id, clipped } => dispatch(EditorCommand::SetLayerClipped {
            layer_id: LayerId(layer_id),
            clipped,
        }),
        SubCmd::SetTool { tool } => dispatch(EditorCommand::SetActiveTool { tool: tool.into() }),
        SubCmd::Undo => dispatch(EditorCommand::Undo),
        SubCmd::Redo => dispatch(EditorCommand::Redo),
        SubCmd::JumpHistory { index } => dispatch(EditorCommand::JumpHistory { index }),
        SubCmd::ToggleRulers => dispatch(EditorCommand::ToggleRulers),
        SubCmd::ToggleGuides => dispatch(EditorCommand::ToggleGuides),
        SubCmd::ToggleGrid => dispatch(EditorCommand::ToggleGrid),
        SubCmd::Focus => dispatch(EditorCommand::FocusWindow),
        SubCmd::Debug { sub } => handle_debug_sub(&rt, &socket, timeout, sub, cli.pretty),
        SubCmd::Journal { sub } => match sub {
            None | Some(JournalSub::Export { output: None }) => {
                match send_ipc(&rt, &socket, timeout, &IpcRequest::JournalExport) {
                    Ok(resp) => {
                        let _ = print_ipc_response(&resp, cli.pretty);
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                        ExitCode::FAILURE
                    }
                }
            }
            Some(JournalSub::Export { output: Some(out) }) => {
                let lines: Vec<String> =
                    match send_ipc(&rt, &socket, timeout, &IpcRequest::JournalExport) {
                        Ok(IpcResponse::JournalRecords { records }) => records
                            .iter()
                            .filter_map(|v| serde_json::to_string(v).ok())
                            .collect(),
                        _ => {
                            let jf = paths.journal_file();
                            if !jf.is_file() {
                                Vec::new()
                            } else {
                                match std::fs::read_to_string(&jf) {
                                    Ok(raw) => raw
                                        .lines()
                                        .filter(|l| !l.trim().is_empty())
                                        .map(str::to_owned)
                                        .collect(),
                                    Err(err) => {
                                        print_json(
                                            &json!({ "ok": false, "error": err.to_string() }),
                                            cli.pretty,
                                        );
                                        return ExitCode::FAILURE;
                                    }
                                }
                            }
                        }
                    };
                let mut payload = lines.join("\n");
                if !payload.is_empty() {
                    payload.push('\n');
                }
                if let Err(err) = write_bytes_atomically(payload.as_bytes(), &out) {
                    print_json(
                        &json!({ "ok": false, "error": err.to_string() }),
                        cli.pretty,
                    );
                    return ExitCode::FAILURE;
                }
                print_json(
                    &json!({ "ok": true, "records": lines.len(), "output": out.to_string_lossy() }),
                    cli.pretty,
                );
                ExitCode::SUCCESS
            }
            Some(JournalSub::Replay {
                input,
                stop_on_error,
            }) => {
                let exe = find_headless_binary();
                let mut cmd = std::process::Command::new(&exe);
                cmd.arg("--replay").arg(&input).arg("--quiet-stderr");
                if stop_on_error {
                    cmd.arg("--stop-on-error");
                }
                match cmd.output() {
                    Ok(out) => {
                        if let Ok(val) = serde_json::from_slice::<Value>(&out.stdout) {
                            print_json(&val, cli.pretty);
                        } else {
                            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
                            print_json(&json!({ "ok": false, "error": stderr }), cli.pretty);
                            return ExitCode::FAILURE;
                        }
                        if out.status.success() {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        }
                    }
                    Err(err) => {
                        print_json(
                            &json!({ "ok": false, "error": format!("cannot invoke {}: {err}", exe.display()) }),
                            cli.pretty,
                        );
                        ExitCode::FAILURE
                    }
                }
            }
        },
        SubCmd::RunScenario { file } => {
            let Ok(raw) = std::fs::read_to_string(&file) else {
                print_json(
                    &json!({ "ok": false, "error": format!("cannot read scenario {}", file.display()) }),
                    cli.pretty,
                );
                return ExitCode::FAILURE;
            };
            let scenario = match parse_scenario::<EditorCommand, EditorQuery>(&raw) {
                Ok(s) => s,
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                    return ExitCode::FAILURE;
                }
            };
            let report = rt.block_on(run_scenario_over_ipc::<
                EditorCommand,
                EditorQuery,
                EditorEvent,
            >(&socket, &scenario));
            print_json(
                &serde_json::to_value(&report).unwrap_or(Value::Null),
                cli.pretty,
            );
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        SubCmd::Shutdown => match send_ipc(&rt, &socket, timeout, &IpcRequest::Quit) {
            Ok(resp) => {
                let _ = print_ipc_response(&resp, cli.pretty);
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                ExitCode::FAILURE
            }
        },
    }
}

fn find_headless_binary() -> PathBuf {
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        for candidate in [
            "photon-image-editor-headless",
            "photon-image-editor-headless-dev",
        ] {
            let sibling = dir.join(candidate);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("photon-image-editor-headless")
}
