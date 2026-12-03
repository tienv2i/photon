//! Lightweight CLI & MCP stdio controller (`photon-image-managerctl`) for
//! controlling `photon-image-manager` (GUI) or `photon-image-manager-headless`,
//! plus offline management of Manager's independent `config.json`.
//!
//! Zero GUI, image decoder, or actor runtime dependencies.

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use comp_open::{SUPPORTED_IMAGE_SPECS, all_supported_extensions};
use fw_automation::{parse_scenario, run_scenario_over_ipc};
use fw_cli::{
    CommonCliArgs, McpServerConfig, McpToolDef, mcp_ipc_result, mcp_text_result, next_req_id,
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
    AppBranding, AppIdentity, AppPaths, RecentItemsFile, load_json_or_recover,
    resolve_app_identity, write_bytes_atomically, write_json_atomically,
};
use manager_protocol::{
    BatchCropAnchor, BatchCropCoordMode, BatchCropUnit, BatchFlipAxis, BatchOutputMode,
    BatchOutputOptions, BatchResample, BatchResizeMode, BatchRotateAngle, IoModeSetting,
    MANAGER_APP_ID_BASE, MANAGER_APP_SLUG, MANAGER_DISPLAY_NAME, MANAGER_ENV_PREFIX,
    ManagerCommand, ManagerConfig, ManagerEvent, ManagerQuery, ManagerSortField, ManagerSortOrder,
    ManagerThumbSize, ManagerViewMode,
};
use serde_json::{Value, json};

const MANAGER_LOG_PREFIX: &str = "manager.jsonl";

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-managerctl",
    version,
    about = "CLI & MCP controller for Photon Manager"
)]
struct Cli {
    #[command(flatten)]
    common: CommonCliArgs,

    #[command(subcommand)]
    command: SubCmd,
}

impl std::ops::Deref for Cli {
    type Target = CommonCliArgs;
    fn deref(&self) -> &Self::Target {
        &self.common
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum QueryTarget {
    State,
    NormalizedState,
    Schema,
    Config,
    ThumbDiagnostics,
    SupportedFormats,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliViewMode {
    Grid,
    List,
    Details,
}

impl From<CliViewMode> for ManagerViewMode {
    fn from(v: CliViewMode) -> Self {
        match v {
            CliViewMode::Grid => Self::Grid,
            CliViewMode::List => Self::List,
            CliViewMode::Details => Self::Details,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSortField {
    Name,
    Modified,
    Size,
    Kind,
}

impl From<CliSortField> for ManagerSortField {
    fn from(v: CliSortField) -> Self {
        match v {
            CliSortField::Name => Self::Name,
            CliSortField::Modified => Self::Modified,
            CliSortField::Size => Self::Size,
            CliSortField::Kind => Self::Kind,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSortOrder {
    Asc,
    Desc,
}

impl From<CliSortOrder> for ManagerSortOrder {
    fn from(v: CliSortOrder) -> Self {
        match v {
            CliSortOrder::Asc => Self::Asc,
            CliSortOrder::Desc => Self::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliThumbSize {
    Xs,
    S,
    M,
    L,
    Xl,
}

impl From<CliThumbSize> for ManagerThumbSize {
    fn from(v: CliThumbSize) -> Self {
        match v {
            CliThumbSize::Xs => Self::Xs,
            CliThumbSize::S => Self::S,
            CliThumbSize::M => Self::M,
            CliThumbSize::L => Self::L,
            CliThumbSize::Xl => Self::Xl,
        }
    }
}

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
    Inspect,
    Action {
        #[arg(long)]
        target_id: String,
        #[arg(long)]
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
enum JournalSub {
    Export {
        #[arg(long)]
        output: PathBuf,
    },
    Replay {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        stop_on_error: bool,
    },
}

#[derive(Debug, Subcommand)]
enum AutomationSub {
    Run {
        #[arg(long)]
        scenario: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliBatchOutputMode {
    Overwrite,
    Alongside,
    Folder,
}

impl From<CliBatchOutputMode> for BatchOutputMode {
    fn from(v: CliBatchOutputMode) -> Self {
        match v {
            CliBatchOutputMode::Overwrite => Self::OverwriteWithBackup,
            CliBatchOutputMode::Alongside => Self::SaveAlongside,
            CliBatchOutputMode::Folder => Self::OutputFolder,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRotateAngle {
    #[value(name = "90cw")]
    Cw90,
    #[value(name = "180")]
    Deg180,
    #[value(name = "90ccw")]
    Ccw90,
}

impl From<CliRotateAngle> for BatchRotateAngle {
    fn from(v: CliRotateAngle) -> Self {
        match v {
            CliRotateAngle::Cw90 => Self::Cw90,
            CliRotateAngle::Deg180 => Self::Deg180,
            CliRotateAngle::Ccw90 => Self::Ccw90,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliFlipAxis {
    Horizontal,
    Vertical,
    Both,
}

impl From<CliFlipAxis> for BatchFlipAxis {
    fn from(v: CliFlipAxis) -> Self {
        match v {
            CliFlipAxis::Horizontal => Self::Horizontal,
            CliFlipAxis::Vertical => Self::Vertical,
            CliFlipAxis::Both => Self::Both,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliResizeMode {
    Fit,
    Pad,
    Stretch,
}

impl From<CliResizeMode> for BatchResizeMode {
    fn from(v: CliResizeMode) -> Self {
        match v {
            CliResizeMode::Fit => Self::FitKeepAspect,
            CliResizeMode::Pad => Self::PadKeepAspect,
            CliResizeMode::Stretch => Self::StretchExact,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliResample {
    Nearest,
    Bilinear,
    Bicubic,
    Gaussian,
    Lanczos,
}

impl From<CliResample> for BatchResample {
    fn from(v: CliResample) -> Self {
        match v {
            CliResample::Nearest => Self::Nearest,
            CliResample::Bilinear => Self::Bilinear,
            CliResample::Bicubic => Self::Bicubic,
            CliResample::Gaussian => Self::Gaussian,
            CliResample::Lanczos => Self::Lanczos,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliCropCoordMode {
    Xy,
    Anchor,
}

impl From<CliCropCoordMode> for BatchCropCoordMode {
    fn from(v: CliCropCoordMode) -> Self {
        match v {
            CliCropCoordMode::Xy => Self::Xy,
            CliCropCoordMode::Anchor => Self::Anchor,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliCropUnit {
    Px,
    Pct,
}

impl From<CliCropUnit> for BatchCropUnit {
    fn from(v: CliCropUnit) -> Self {
        match v {
            CliCropUnit::Px => Self::Pixels,
            CliCropUnit::Pct => Self::Percent,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliCropAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl From<CliCropAnchor> for BatchCropAnchor {
    fn from(v: CliCropAnchor) -> Self {
        match v {
            CliCropAnchor::TopLeft => Self::TopLeft,
            CliCropAnchor::TopCenter => Self::TopCenter,
            CliCropAnchor::TopRight => Self::TopRight,
            CliCropAnchor::MiddleLeft => Self::MiddleLeft,
            CliCropAnchor::Center => Self::Center,
            CliCropAnchor::MiddleRight => Self::MiddleRight,
            CliCropAnchor::BottomLeft => Self::BottomLeft,
            CliCropAnchor::BottomCenter => Self::BottomCenter,
            CliCropAnchor::BottomRight => Self::BottomRight,
        }
    }
}

fn parse_hex_rgba(raw: &str) -> Result<[u8; 4], String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") {
        return Ok([0, 0, 0, 0]);
    }
    let hex = trimmed.trim_start_matches('#');
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            let g = u8::from_str_radix(&hex[2..4], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            let b = u8::from_str_radix(&hex[4..6], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            Ok([r, g, b, 255])
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            let g = u8::from_str_radix(&hex[2..4], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            let b = u8::from_str_radix(&hex[4..6], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            let a = u8::from_str_radix(&hex[6..8], 16)
                .map_err(|_| format!("invalid hex color: {raw}"))?;
            Ok([r, g, b, a])
        }
        _ => Err(format!(
            "expected #RRGGBB, #RRGGBBAA, or transparent; got {raw}"
        )),
    }
}

#[derive(Debug, Subcommand)]
enum SubCmd {
    Status,
    Capabilities,
    Query {
        #[arg(value_enum, default_value_t = QueryTarget::State)]
        target: QueryTarget,
    },
    Open {
        path: String,
    },
    /// Open parent folder of a file and reveal/select it
    Reveal {
        path: String,
    },
    Up,
    Refresh,
    Select {
        paths: Vec<String>,
    },
    ViewMode {
        #[arg(value_enum)]
        mode: CliViewMode,
    },
    Sort {
        #[arg(value_enum)]
        field: CliSortField,
        #[arg(long, value_enum)]
        order: Option<CliSortOrder>,
    },
    ThumbSize {
        #[arg(value_enum)]
        size: CliThumbSize,
    },
    Hidden {
        #[arg(action = clap::ArgAction::Set)]
        show: bool,
    },
    IoMode {
        #[arg(value_enum)]
        mode: CliIoMode,
    },
    Focus,
    /// Batch rotate eligible selected raster images
    BatchRotate {
        #[arg(long, value_enum, default_value_t = CliRotateAngle::Cw90)]
        angle: CliRotateAngle,
        #[arg(long, value_enum, default_value_t = CliBatchOutputMode::Overwrite)]
        output: CliBatchOutputMode,
        #[arg(long)]
        output_dir: Option<String>,
        #[arg(long, default_value_t = 94)]
        quality: u8,
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Batch flip eligible selected raster images
    BatchFlip {
        #[arg(long, value_enum, default_value_t = CliFlipAxis::Horizontal)]
        axis: CliFlipAxis,
        #[arg(long, value_enum, default_value_t = CliBatchOutputMode::Overwrite)]
        output: CliBatchOutputMode,
        #[arg(long)]
        output_dir: Option<String>,
        #[arg(long, default_value_t = 94)]
        quality: u8,
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Batch resize eligible selected raster images (supports Fill & Pad with color)
    BatchResize {
        #[arg(long, value_enum, default_value_t = CliResizeMode::Fit)]
        mode: CliResizeMode,
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum, default_value_t = CliResample::Lanczos)]
        resample: CliResample,
        #[arg(long, default_value = "#000000")]
        pad_color: String,
        #[arg(long, value_enum, default_value_t = CliBatchOutputMode::Overwrite)]
        output: CliBatchOutputMode,
        #[arg(long)]
        output_dir: Option<String>,
        #[arg(long, default_value_t = 94)]
        quality: u8,
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Batch crop eligible selected raster images (X/Y or 9-point Anchor)
    BatchCrop {
        #[arg(long, value_enum, default_value_t = CliCropCoordMode::Anchor)]
        coord_mode: CliCropCoordMode,
        #[arg(long, value_enum, default_value_t = CliCropUnit::Px)]
        unit: CliCropUnit,
        #[arg(long, default_value_t = 0)]
        x: u32,
        #[arg(long, default_value_t = 0)]
        y: u32,
        #[arg(long, value_enum, default_value_t = CliCropAnchor::Center)]
        anchor: CliCropAnchor,
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum, default_value_t = CliBatchOutputMode::Overwrite)]
        output: CliBatchOutputMode,
        #[arg(long)]
        output_dir: Option<String>,
        #[arg(long, default_value_t = 94)]
        quality: u8,
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Cancel any currently running batch operation
    BatchCancel,
    Formats,
    Recent {
        #[arg(long)]
        clear: bool,
    },
    Config {
        #[command(subcommand)]
        sub: ConfigSub,
    },
    Logs {
        #[arg(long)]
        last: Option<usize>,
        #[arg(long)]
        request_id: Option<String>,
    },
    Debug {
        #[command(subcommand)]
        sub: DebugSub,
    },
    Journal {
        #[command(subcommand)]
        sub: JournalSub,
    },
    Automation {
        #[command(subcommand)]
        sub: AutomationSub,
    },
    Mcp,
    Quit,
}

type Req = IpcRequest<ManagerCommand, ManagerQuery>;
type Resp = IpcResponse<ManagerEvent>;

fn manager_branding() -> AppBranding {
    AppBranding::simple(
        MANAGER_APP_SLUG,
        MANAGER_APP_ID_BASE,
        MANAGER_DISPLAY_NAME,
        MANAGER_ENV_PREFIX,
    )
}

fn active_config_path(paths: &AppPaths, explicit_file: Option<&Path>) -> PathBuf {
    if let Some(f) = explicit_file {
        return f.to_path_buf();
    }
    if let Ok(env_cfg) = std::env::var(format!("{MANAGER_ENV_PREFIX}_CONFIG"))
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

fn emit_client_err(code: &str, message: String, compact: bool) -> String {
    let err = ProtocolError::new(code, message.clone());
    print_json(&json!({ "ok": false, "error": err }), compact);
    message
}

async fn send_req(socket: &Path, req: &Req, timeout_ms: u64) -> Result<Resp, String> {
    let total = Duration::from_millis(timeout_ms.clamp(50, 60_000));
    let connect = total.min(Duration::from_secs(2));
    send_once_timeout(socket, req, connect, total).await
}

async fn send_cmd(
    socket: &Path,
    cmd: ManagerCommand,
    cli: &Cli,
    compact: bool,
) -> Result<(), String> {
    let mut env = Envelope::new(next_req_id("cli"), ClientKind::Cli, cmd);
    env.expected_revision = cli.expected_revision;
    env.idempotency_key = cli.idempotency_key.clone();
    let resp = send_req(socket, &Req::Dispatch { envelope: env }, cli.timeout_ms)
        .await
        .map_err(|e| emit_client_err("ipc_error", e, compact))?;
    print_ipc_response(&resp, compact)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let compact = !cli.pretty;

    let (identity, paths) = match resolve_app_identity(
        manager_branding(),
        cli.profile.as_deref(),
        cli.sandbox_dir.clone(),
        Some(&cli.instance),
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
    ) {
        Ok(res) => res,
        Err(err) => {
            let _ = emit_client_err("invalid_identity", err, compact);
            return ExitCode::FAILURE;
        }
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            let _ = emit_client_err("runtime_error", err.to_string(), compact);
            return ExitCode::FAILURE;
        }
    };

    match rt.block_on(run_cli(&cli, &identity, &paths, compact)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

async fn run_cli(
    cli: &Cli,
    identity: &AppIdentity,
    paths: &AppPaths,
    compact: bool,
) -> Result<(), String> {
    let socket = &paths.socket_path;
    match &cli.command {
        SubCmd::Status => {
            let resp = send_req(socket, &Req::Status, cli.timeout_ms)
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
            print_ipc_response(&resp, compact)
        }
        SubCmd::Capabilities => {
            let resp = send_req(socket, &Req::Capabilities, cli.timeout_ms)
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
            print_ipc_response(&resp, compact)
        }
        SubCmd::Query { target } => {
            let query = match target {
                QueryTarget::State => ManagerQuery::State,
                QueryTarget::NormalizedState => ManagerQuery::NormalizedState,
                QueryTarget::Schema => ManagerQuery::Schema,
                QueryTarget::Config => ManagerQuery::Config,
                QueryTarget::ThumbDiagnostics => ManagerQuery::ThumbDiagnostics,
                QueryTarget::SupportedFormats => ManagerQuery::SupportedFormats,
            };
            let resp = send_req(socket, &Req::Query { query }, cli.timeout_ms)
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
            print_ipc_response(&resp, compact)
        }
        SubCmd::Open { path } => {
            send_cmd(
                socket,
                ManagerCommand::OpenFolder { path: path.clone() },
                cli,
                compact,
            )
            .await
        }
        SubCmd::Reveal { path } => {
            send_cmd(
                socket,
                ManagerCommand::RevealFile { path: path.clone() },
                cli,
                compact,
            )
            .await
        }
        SubCmd::Up => send_cmd(socket, ManagerCommand::NavigateUp, cli, compact).await,
        SubCmd::Refresh => send_cmd(socket, ManagerCommand::Refresh, cli, compact).await,
        SubCmd::Select { paths: items } => {
            send_cmd(
                socket,
                ManagerCommand::Select {
                    paths: items.clone(),
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::ViewMode { mode } => {
            send_cmd(
                socket,
                ManagerCommand::SetViewMode {
                    mode: (*mode).into(),
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::Sort { field, order } => {
            send_cmd(
                socket,
                ManagerCommand::SetSortField {
                    field: (*field).into(),
                },
                cli,
                compact,
            )
            .await?;
            if let Some(ord) = order {
                send_cmd(
                    socket,
                    ManagerCommand::SetSortOrder {
                        order: (*ord).into(),
                    },
                    cli,
                    compact,
                )
                .await?;
            }
            Ok(())
        }
        SubCmd::ThumbSize { size } => {
            send_cmd(
                socket,
                ManagerCommand::SetThumbSize {
                    size: (*size).into(),
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::Hidden { show } => {
            send_cmd(
                socket,
                ManagerCommand::SetShowHidden { show: *show },
                cli,
                compact,
            )
            .await
        }
        SubCmd::IoMode { mode } => {
            send_cmd(
                socket,
                ManagerCommand::SetIoMode {
                    mode: (*mode).into(),
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::Focus => send_cmd(socket, ManagerCommand::FocusWindow, cli, compact).await,
        SubCmd::BatchRotate {
            angle,
            output,
            output_dir,
            quality,
            paths,
        } => {
            send_cmd(
                socket,
                ManagerCommand::BatchRotate {
                    paths: paths.clone(),
                    angle: (*angle).into(),
                    output: BatchOutputOptions {
                        mode: (*output).into(),
                        output_folder: output_dir.clone(),
                        jpeg_quality: *quality,
                    },
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::BatchFlip {
            axis,
            output,
            output_dir,
            quality,
            paths,
        } => {
            send_cmd(
                socket,
                ManagerCommand::BatchFlip {
                    paths: paths.clone(),
                    axis: (*axis).into(),
                    output: BatchOutputOptions {
                        mode: (*output).into(),
                        output_folder: output_dir.clone(),
                        jpeg_quality: *quality,
                    },
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::BatchResize {
            mode,
            width,
            height,
            resample,
            pad_color,
            output,
            output_dir,
            quality,
            paths,
        } => {
            let pad_color_rgba = parse_hex_rgba(pad_color)?;
            send_cmd(
                socket,
                ManagerCommand::BatchResize {
                    paths: paths.clone(),
                    mode: (*mode).into(),
                    width: *width,
                    height: *height,
                    resample: (*resample).into(),
                    pad_color_rgba,
                    output: BatchOutputOptions {
                        mode: (*output).into(),
                        output_folder: output_dir.clone(),
                        jpeg_quality: *quality,
                    },
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::BatchCrop {
            coord_mode,
            unit,
            x,
            y,
            anchor,
            width,
            height,
            output,
            output_dir,
            quality,
            paths,
        } => {
            send_cmd(
                socket,
                ManagerCommand::BatchCrop {
                    paths: paths.clone(),
                    coord_mode: (*coord_mode).into(),
                    unit: (*unit).into(),
                    x: *x,
                    y: *y,
                    anchor: (*anchor).into(),
                    width: *width,
                    height: *height,
                    output: BatchOutputOptions {
                        mode: (*output).into(),
                        output_folder: output_dir.clone(),
                        jpeg_quality: *quality,
                    },
                },
                cli,
                compact,
            )
            .await
        }
        SubCmd::BatchCancel => send_cmd(socket, ManagerCommand::CancelBatchJob, cli, compact).await,
        SubCmd::Formats => {
            print_json(
                &json!({
                    "total_extensions": all_supported_extensions().len(),
                    "extensions": all_supported_extensions(),
                    "specs": SUPPORTED_IMAGE_SPECS.iter().map(|s| json!({
                        "id": s.id,
                        "family": format!("{:?}", s.family),
                        "extensions": s.extensions,
                    })).collect::<Vec<_>>(),
                }),
                compact,
            );
            Ok(())
        }
        SubCmd::Recent { clear } => {
            let rpath = paths.recent_items_file();
            if *clear {
                let empty = RecentItemsFile::default();
                let _ = empty.save(&rpath);
                print_json(&json!({ "ok": true, "items": [] }), compact);
            } else {
                let recent = RecentItemsFile::load(&rpath);
                print_json(
                    &json!({ "recent_file": rpath.to_string_lossy(), "items": recent.items }),
                    compact,
                );
            }
            Ok(())
        }
        SubCmd::Config { sub } => match sub {
            ConfigSub::Path => {
                let resolved = active_config_path(paths, None);
                print_json(
                    &json!({
                        "app_id": identity.app_id,
                        "profile": identity.profile.as_str(),
                        "instance_id": identity.instance_id,
                        "active_config_file": resolved.to_string_lossy(),
                        "shared_app_config_file": paths.shared_app_config_file().to_string_lossy(),
                        "instance_config_file": paths.config_file().to_string_lossy(),
                        "thumb_cache_dir": paths.cache_dir.join("thumbs").to_string_lossy(),
                    }),
                    compact,
                );
                Ok(())
            }
            ConfigSub::Show { file } => {
                let target = active_config_path(paths, file.as_deref());
                let exists = target.is_file();
                let (cfg, _) = load_json_or_recover(
                    &target,
                    "manager_config",
                    |loaded: ManagerConfig| {
                        let clean = loaded.clone().sanitized();
                        let changed = clean != loaded;
                        (clean, changed)
                    },
                    ManagerConfig::default,
                );
                print_json(
                    &json!({
                        "config_file": target.to_string_lossy(),
                        "exists_on_disk": exists,
                        "config": cfg,
                    }),
                    compact,
                );
                Ok(())
            }
            ConfigSub::Init { file, force } => {
                let target = file
                    .clone()
                    .unwrap_or_else(|| paths.shared_app_config_file());
                if target.exists() && !*force {
                    return Err(emit_client_err(
                        "already_exists",
                        format!("config file {} already exists", target.display()),
                        compact,
                    ));
                }
                let default_cfg = ManagerConfig::default();
                write_json_atomically(&default_cfg, &target)
                    .map_err(|e| emit_client_err("config_write_error", e.to_string(), compact))?;
                print_json(
                    &json!({
                        "ok": true,
                        "config_file": target.to_string_lossy(),
                        "config": default_cfg,
                    }),
                    compact,
                );
                Ok(())
            }
            ConfigSub::Validate { file } => {
                let target = active_config_path(paths, file.as_deref());
                if !target.is_file() {
                    return Err(emit_client_err(
                        "file_not_found",
                        format!("config file not found: {}", target.display()),
                        compact,
                    ));
                }
                let raw = fs::read_to_string(&target)
                    .map_err(|e| emit_client_err("config_read_error", e.to_string(), compact))?;
                let parsed: ManagerConfig = serde_json::from_str(&raw)
                    .map_err(|e| emit_client_err("invalid_config_json", e.to_string(), compact))?;
                let sanitized = parsed.clone().sanitized();
                print_json(
                    &json!({
                        "ok": true,
                        "config_file": target.to_string_lossy(),
                        "effective_config": sanitized,
                    }),
                    compact,
                );
                Ok(())
            }
        },
        SubCmd::Logs { last, request_id } => {
            let entries = read_jsonl_logs(
                &paths.log_dir,
                MANAGER_LOG_PREFIX,
                *last,
                request_id.as_deref(),
            )
            .map_err(|e| emit_client_err("log_read_error", e.to_string(), compact))?;
            print_json(&json!({ "entries": entries }), compact);
            Ok(())
        }
        SubCmd::Debug { sub } => match sub {
            DebugSub::Screenshot {
                output,
                min_revision,
                min_generation,
                timeout_ms,
            } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let req = ScreenshotRequest {
                    request_id: next_req_id("shot"),
                    target_window: None,
                    min_revision: *min_revision,
                    min_generation: *min_generation,
                    timeout_ms: req_timeout,
                };
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::Screenshot(req),
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;

                if let IpcResponse::Debug {
                    response: DebugResponse::Screenshot(artifact),
                } = &resp
                    && let Some(out_path) = output
                {
                    let bytes = fs::read(&artifact.artifact_path).map_err(|e| {
                        emit_client_err("artifact_read_error", e.to_string(), compact)
                    })?;
                    write_bytes_atomically(&bytes, out_path).map_err(|e| {
                        emit_client_err("artifact_write_error", e.to_string(), compact)
                    })?;
                    let mut v = serde_json::to_value(artifact).unwrap_or_default();
                    v["copied_to"] = Value::String(out_path.to_string_lossy().into_owned());
                    print_json(&v, compact);
                    return Ok(());
                }
                print_ipc_response(&resp, compact)
            }
            DebugSub::UiTree { timeout_ms } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::UiTree {
                            timeout_ms: req_timeout,
                        },
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            DebugSub::Inspect => {
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::Inspect,
                    },
                    cli.timeout_ms,
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            DebugSub::Action {
                target_id,
                action,
                timeout_ms,
            } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::GuiAction(GuiActionRequest {
                            request_id: next_req_id("act"),
                            target_id: target_id.clone(),
                            action: action.clone(),
                            timeout_ms: req_timeout,
                        }),
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            DebugSub::Resize {
                width,
                height,
                unit,
                unmaximize,
                allow_below_min,
                timeout_ms,
            } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::ResizeWindow(WindowResizeRequest {
                            request_id: next_req_id("resize"),
                            width: *width,
                            height: *height,
                            unit: match unit {
                                CliResizeUnit::Px => ResizeUnit::Px,
                                CliResizeUnit::Pt => ResizeUnit::Pt,
                            },
                            unmaximize: *unmaximize,
                            allow_below_min: *allow_below_min,
                            timeout_ms: req_timeout,
                        }),
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            DebugSub::WakeUp { token, timeout_ms } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::WindowControl(WindowControlRequest {
                            request_id: next_req_id("wake"),
                            action: WindowControlAction::WakeUp,
                            activation_token: token.clone(),
                            timeout_ms: req_timeout,
                        }),
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            DebugSub::Restore { timeout_ms } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::WindowControl(WindowControlRequest {
                            request_id: next_req_id("restore"),
                            action: WindowControlAction::Restore,
                            activation_token: None,
                            timeout_ms: req_timeout,
                        }),
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            DebugSub::Unmaximize { timeout_ms } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::WindowControl(WindowControlRequest {
                            request_id: next_req_id("unmax"),
                            action: WindowControlAction::Unmaximize,
                            activation_token: None,
                            timeout_ms: req_timeout,
                        }),
                    },
                    req_timeout.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
        },
        SubCmd::Journal { sub } => match sub {
            JournalSub::Export { output } => {
                let lines: Vec<String> = match send_req(socket, &Req::JournalExport, cli.timeout_ms)
                    .await
                {
                    Ok(IpcResponse::JournalRecords { records }) => records
                        .iter()
                        .filter_map(|v| serde_json::to_string(v).ok())
                        .collect(),
                    _ => {
                        let jf = paths.journal_file();
                        if !jf.is_file() {
                            Vec::new()
                        } else {
                            fs::read_to_string(&jf)
                                .map_err(|e| {
                                    emit_client_err("journal_read_error", e.to_string(), compact)
                                })?
                                .lines()
                                .filter(|l| !l.trim().is_empty())
                                .map(str::to_owned)
                                .collect()
                        }
                    }
                };
                let mut payload = lines.join("\n");
                if !payload.is_empty() {
                    payload.push('\n');
                }
                write_bytes_atomically(payload.as_bytes(), output)
                    .map_err(|e| emit_client_err("journal_write_error", e.to_string(), compact))?;
                print_json(
                    &json!({ "ok": true, "records": lines.len(), "output": output.to_string_lossy() }),
                    compact,
                );
                Ok(())
            }
            JournalSub::Replay {
                input,
                stop_on_error,
            } => {
                let exe = find_headless_binary();
                let mut cmd = std::process::Command::new(&exe);
                cmd.arg("--replay").arg(input).arg("--quiet-stderr");
                if *stop_on_error {
                    cmd.arg("--stop-on-error");
                }
                let out = cmd.output().map_err(|e| {
                    emit_client_err(
                        "replay_runner_unavailable",
                        format!("cannot invoke {}: {e}", exe.display()),
                        compact,
                    )
                })?;
                if let Ok(val) = serde_json::from_slice::<Value>(&out.stdout) {
                    print_json(&val, compact);
                } else {
                    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
                    return Err(emit_client_err("replay_failed", stderr, compact));
                }
                if out.status.success() {
                    Ok(())
                } else {
                    Err("replay reported divergences or failure".to_owned())
                }
            }
        },
        SubCmd::Automation { sub } => match sub {
            AutomationSub::Run { scenario } => {
                let raw = fs::read_to_string(scenario)
                    .map_err(|e| emit_client_err("scenario_read_error", e.to_string(), compact))?;
                let parsed = parse_scenario::<ManagerCommand, ManagerQuery>(&raw)
                    .map_err(|e| emit_client_err("scenario_parse_error", e, compact))?;
                let report = run_scenario_over_ipc::<ManagerCommand, ManagerQuery, ManagerEvent>(
                    socket, &parsed,
                )
                .await;
                let ok = report.ok;
                print_json(&serde_json::to_value(report).unwrap_or_default(), compact);
                if ok {
                    Ok(())
                } else {
                    Err("scenario failed".to_owned())
                }
            }
        },
        SubCmd::Mcp => run_mcp_bridge(socket.to_path_buf(), cli.timeout_ms).await,
        SubCmd::Quit => {
            let resp = send_req(socket, &Req::Quit, cli.timeout_ms)
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
            print_ipc_response(&resp, compact)
        }
    }
}

fn find_headless_binary() -> PathBuf {
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        for candidate in [
            "photon-image-manager-headless",
            "photon-image-manager-headless-dev",
        ] {
            let sibling = dir.join(candidate);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("photon-image-manager-headless")
}

fn read_jsonl_logs(
    log_dir: &Path,
    prefix: &str,
    last: Option<usize>,
    request_id: Option<&str>,
) -> std::io::Result<Vec<Value>> {
    if !log_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = fs::read_dir(log_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix))
        })
        .collect();
    files.sort();
    let Some(latest) = files.pop() else {
        return Ok(Vec::new());
    };
    let reader = BufReader::new(File::open(latest)?);
    let mut entries = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(req) = request_id
            && !line.contains(req)
        {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            entries.push(v);
        }
    }
    if let Some(limit) = last
        && entries.len() > limit
    {
        entries = entries.split_off(entries.len() - limit);
    }
    Ok(entries)
}

async fn run_mcp_bridge(socket: PathBuf, timeout_ms: u64) -> Result<(), String> {
    let tools = vec![
        McpToolDef {
            name: "manager_status".to_owned(),
            description: "Query manager readiness, mode, revision, and capabilities".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "manager_query".to_owned(),
            description: "Query manager state, normalized_state, config, thumb_diagnostics, supported_formats, or schema".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": ["state", "normalized_state", "config", "thumb_diagnostics", "supported_formats", "schema"]
                    }
                }
            }),
        },
        McpToolDef {
            name: "manager_dispatch".to_owned(),
            description: "Dispatch a typed ManagerCommand envelope".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["command"],
                "properties": {
                    "command": { "type": "object" },
                    "expected_revision": { "type": "integer" },
                    "idempotency_key": { "type": "string" }
                }
            }),
        },
        McpToolDef {
            name: "manager_screenshot".to_owned(),
            description: "Capture GUI viewport screenshot".to_owned(),
            input_schema: json!({ "type": "object", "properties": { "timeout_ms": { "type": "integer" } } }),
        },
        McpToolDef {
            name: "manager_ui_tree".to_owned(),
            description: "Inspect semantic UI tree of the GUI window".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "manager_diagnostics".to_owned(),
            description: "Inspect status, recent errors, journal, and artifact paths".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        window_resize_tool_def("manager_resize_window"),
        window_control_tool_def("manager_window_control"),
    ];

    let config = McpServerConfig {
        server_name: "photon-image-managerctl".to_owned(),
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
    };

    serve_mcp_stdio(config, tools, move |name, args| {
        let sock = socket.clone();
        async move {
            match name.as_str() {
                "manager_status" => mcp_ipc_result(send_req(&sock, &Req::Status, timeout_ms).await),
                "manager_query" => {
                    let q = match args
                        .get("target")
                        .and_then(Value::as_str)
                        .unwrap_or("state")
                    {
                        "normalized_state" => ManagerQuery::NormalizedState,
                        "config" => ManagerQuery::Config,
                        "thumb_diagnostics" => ManagerQuery::ThumbDiagnostics,
                        "supported_formats" => ManagerQuery::SupportedFormats,
                        "schema" => ManagerQuery::Schema,
                        _ => ManagerQuery::State,
                    };
                    mcp_ipc_result(send_req(&sock, &Req::Query { query: q }, timeout_ms).await)
                }
                "manager_dispatch" => {
                    let Some(cmd_val) = args.get("command").cloned() else {
                        return mcp_text_result("missing 'command' object".to_owned(), true);
                    };
                    let cmd: ManagerCommand = match serde_json::from_value(cmd_val) {
                        Ok(c) => c,
                        Err(e) => {
                            return mcp_text_result(format!("invalid ManagerCommand: {e}"), true);
                        }
                    };
                    let mut env = Envelope::new(next_req_id("mcp"), ClientKind::Mcp, cmd);
                    env.expected_revision = args.get("expected_revision").and_then(Value::as_u64);
                    env.idempotency_key = args
                        .get("idempotency_key")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    mcp_ipc_result(
                        send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await,
                    )
                }
                "manager_screenshot" => {
                    let shot_timeout = args
                        .get("timeout_ms")
                        .and_then(Value::as_u64)
                        .unwrap_or(timeout_ms);
                    let req = ScreenshotRequest {
                        request_id: next_req_id("mcp-shot"),
                        target_window: None,
                        min_revision: None,
                        min_generation: None,
                        timeout_ms: shot_timeout,
                    };
                    mcp_ipc_result(
                        send_req(
                            &sock,
                            &Req::Debug {
                                request: DebugRequest::Screenshot(req),
                            },
                            shot_timeout.saturating_add(1_000),
                        )
                        .await,
                    )
                }
                "manager_ui_tree" => mcp_ipc_result(
                    send_req(
                        &sock,
                        &Req::Debug {
                            request: DebugRequest::UiTree { timeout_ms },
                        },
                        timeout_ms.saturating_add(1_000),
                    )
                    .await,
                ),
                "manager_diagnostics" => mcp_ipc_result(
                    send_req(
                        &sock,
                        &Req::Debug {
                            request: DebugRequest::Inspect,
                        },
                        timeout_ms,
                    )
                    .await,
                ),
                "manager_resize_window" => {
                    match parse_window_resize_args(next_req_id("mcp-resize"), &args, timeout_ms) {
                        Ok(request) => mcp_ipc_result(
                            send_req(
                                &sock,
                                &Req::Debug { request },
                                timeout_ms.saturating_add(1_000),
                            )
                            .await,
                        ),
                        Err(err) => mcp_text_result(err, true),
                    }
                }
                "manager_window_control" => {
                    match parse_window_control_args(next_req_id("mcp-winctl"), &args, timeout_ms) {
                        Ok(request) => mcp_ipc_result(
                            send_req(
                                &sock,
                                &Req::Debug { request },
                                timeout_ms.saturating_add(1_000),
                            )
                            .await,
                        ),
                        Err(err) => mcp_text_result(err, true),
                    }
                }
                other => mcp_text_result(format!("unknown MCP tool: {other}"), true),
            }
        }
    })
    .await
}
