//! Lightweight CLI & MCP stdio controller (`photon-image-viewerctl`) for
//! controlling either `photon-image-viewer` (GUI) or `photon-image-viewer-headless`,
//! plus offline management of Viewer's independent `config.json`.
//!
//! Zero GUI, image decoder, or actor runtime dependencies.

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use comp_open::{SUPPORTED_IMAGE_SPECS, all_supported_extensions, viewer_desktop_mime_string};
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
    resolve_app_config_path, resolve_app_identity, write_bytes_atomically, write_json_atomically,
};
use serde_json::{Value, json};
use viewer_protocol::{
    IoModeSetting, ManhwaFitMode, VIEWER_APP_ID_BASE, VIEWER_APP_SLUG, VIEWER_DISPLAY_NAME,
    VIEWER_ENV_PREFIX, ViewerCommand, ViewerConfig, ViewerEditOp, ViewerEditRequest, ViewerEvent,
    ViewerExportFormat, ViewerExportOptions, ViewerExportRequest, ViewerPdfFit, ViewerPdfLayout,
    ViewerPdfPaper, ViewerPluginActionRequest, ViewerPrintRequest, ViewerQuery,
    ViewerRegionSelection, ViewerResample, ViewerViewMode,
};

const VIEWER_LOG_PREFIX: &str = "viewer.jsonl";
const SCREENSHOT_WAIT_THUMBS_TAG: &str = "root+filmstrip";

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-viewerctl",
    version,
    about = "CLI & MCP controller for Photon Viewer"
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
    IoDiagnostics,
    FilmstripStatus,
    ViewportDiagnostics,
    Plugins,
    Config,
    SupportedFormats,
    Edits,
    PrintDestinations,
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliViewMode {
    Single,
    Dual,
    Vertical,
}

impl From<CliViewMode> for ViewerViewMode {
    fn from(v: CliViewMode) -> Self {
        match v {
            CliViewMode::Single => Self::Single,
            CliViewMode::Dual => Self::Dual,
            CliViewMode::Vertical => Self::Vertical,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliManhwaFitMode {
    Auto,
    Width,
    Original,
}

impl From<CliManhwaFitMode> for ManhwaFitMode {
    fn from(v: CliManhwaFitMode) -> Self {
        match v {
            CliManhwaFitMode::Auto => Self::Auto,
            CliManhwaFitMode::Width => Self::Width,
            CliManhwaFitMode::Original => Self::Original,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    Png,
    Jpeg,
    Webp,
    Tiff,
    Bmp,
    Tga,
    Qoi,
    Gif,
    Ico,
    Pnm,
    Hdr,
    Exr,
    Farbfeld,
    Pdf,
}

impl From<CliExportFormat> for ViewerExportFormat {
    fn from(v: CliExportFormat) -> Self {
        match v {
            CliExportFormat::Png => Self::Png,
            CliExportFormat::Jpeg => Self::Jpeg,
            CliExportFormat::Webp => Self::Webp,
            CliExportFormat::Tiff => Self::Tiff,
            CliExportFormat::Bmp => Self::Bmp,
            CliExportFormat::Tga => Self::Tga,
            CliExportFormat::Qoi => Self::Qoi,
            CliExportFormat::Gif => Self::Gif,
            CliExportFormat::Ico => Self::Ico,
            CliExportFormat::Pnm => Self::Pnm,
            CliExportFormat::Hdr => Self::Hdr,
            CliExportFormat::Exr => Self::Exr,
            CliExportFormat::Farbfeld => Self::Farbfeld,
            CliExportFormat::Pdf => Self::Pdf,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPdfPaper {
    A4,
    Letter,
    #[value(name = "fit-to-image", alias = "fit")]
    FitToImage,
}

impl From<CliPdfPaper> for ViewerPdfPaper {
    fn from(v: CliPdfPaper) -> Self {
        match v {
            CliPdfPaper::A4 => Self::A4,
            CliPdfPaper::Letter => Self::Letter,
            CliPdfPaper::FitToImage => Self::FitToImage,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPdfFit {
    Contain,
    Cover,
    Stretch,
}

impl From<CliPdfFit> for ViewerPdfFit {
    fn from(v: CliPdfFit) -> Self {
        match v {
            CliPdfFit::Contain => Self::Contain,
            CliPdfFit::Cover => Self::Cover,
            CliPdfFit::Stretch => Self::Stretch,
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

impl From<CliResample> for ViewerResample {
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
enum CliFlipAxis {
    Horizontal,
    Vertical,
}

/// Shared Quick Edit flags (`--rotate/--flip-h/--flip-v/--crop/--resize`).
#[derive(Debug, Clone, clap::Args, Default)]
struct QuickEditArgs {
    /// Rotate the output clockwise by 90, 180, or 270 degrees
    #[arg(long)]
    rotate: Option<u16>,
    /// Mirror horizontally
    #[arg(long)]
    flip_h: bool,
    /// Mirror vertically
    #[arg(long)]
    flip_v: bool,
    /// Crop to a normalized source rectangle `x,y,w,h` (`0..1`)
    #[arg(long)]
    crop: Option<String>,
    /// Resize to `WxH` pixels
    #[arg(long)]
    resize: Option<String>,
    /// Resample kernel for `--resize`
    #[arg(long, value_enum)]
    resample: Option<CliResample>,
    /// Re-apply the viewer's display rotation/flip so the file matches the screen
    #[arg(long, default_value_t = true, action = ArgAction::Set)]
    include_view_transform: bool,
}

/// Shared PDF layout flags (`--paper/--pdf-fit/--pdf-margin`).
#[derive(Debug, Clone, clap::Args, Default)]
struct PdfLayoutArgs {
    #[arg(long, value_enum)]
    paper: Option<CliPdfPaper>,
    #[arg(long, value_enum)]
    pdf_fit: Option<CliPdfFit>,
    /// PDF margin in points on every side
    #[arg(long)]
    pdf_margin: Option<f32>,
}

impl PdfLayoutArgs {
    fn resolve(&self) -> ViewerPdfLayout {
        let mut layout = ViewerPdfLayout::default();
        if let Some(paper) = self.paper {
            layout.paper = paper.into();
        }
        if let Some(fit) = self.pdf_fit {
            layout.fit = fit.into();
        }
        if let Some(margin) = self.pdf_margin {
            layout.margin_pt = margin;
        }
        layout.sanitized()
    }
}

impl QuickEditArgs {
    fn resolve(&self) -> Result<ViewerEditRequest, String> {
        let mut ops = Vec::new();
        if let Some(degrees) = self.rotate {
            if !matches!(degrees, 0 | 90 | 180 | 270) {
                return Err(format!(
                    "invalid --rotate {degrees}: expected 90, 180, or 270"
                ));
            }
            if degrees != 0 {
                ops.push(ViewerEditOp::Rotate {
                    quarters: (degrees / 90) as u8,
                });
            }
        }
        if self.flip_h {
            ops.push(ViewerEditOp::FlipHorizontal);
        }
        if self.flip_v {
            ops.push(ViewerEditOp::FlipVertical);
        }
        if let Some(raw) = self.crop.as_deref() {
            ops.push(parse_crop_op(raw)?);
        }
        if let Some(raw) = self.resize.as_deref() {
            let (width, height) = parse_resize_target(raw)?;
            ops.push(ViewerEditOp::Resize {
                width,
                height,
                resample: self.resample.unwrap_or(CliResample::Bilinear).into(),
                pad_rgba: None,
            });
        }
        Ok(ViewerEditRequest {
            ops,
            include_view_transform: self.include_view_transform,
            include_color_adjust: true,
            color: None,
        })
    }
}

#[derive(Debug, Subcommand)]
enum SubCmd {
    /// Query instance readiness, mode, PID, and revision
    Status,
    /// Query instance capability flags
    Capabilities,
    /// Query domain state, I/O diagnostics, filmstrip status, or protocol schemas
    Query {
        #[arg(default_value = "state")]
        target: QueryTarget,
    },
    /// Open one or more image files, folders, or `file://` URIs
    Open {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Print supported image formats, extensions, and XDG MIME types (offline)
    Formats,
    /// Inspect or clear recently opened files/folders (`recent.json`)
    Recent {
        #[arg(long)]
        clear: bool,
    },
    /// Select a specific playlist index (`0..len`)
    Select { index: usize },
    /// Advance to next image in playlist
    Next,
    /// Move to previous image in playlist
    Previous,
    /// Set logical zoom factor (e.g. 1.5)
    Zoom { zoom: f32 },
    /// Pan viewport by delta pixels
    Pan {
        #[arg(long, allow_hyphen_values = true)]
        dx: f32,
        #[arg(long, allow_hyphen_values = true)]
        dy: f32,
    },
    /// Show image at exact 1:1 (100%) pixel size
    ActualSize,
    /// Reset fit/zoom/pan to defaults (Fit to Window)
    ResetView,
    /// Rotate active image 90 degrees counter-clockwise
    RotateLeft,
    /// Rotate active image 90 degrees clockwise
    RotateRight,
    /// Reset active image rotation back to 0 degrees
    ResetRotation,
    /// Toggle horizontal mirror flip
    FlipHorizontal,
    /// Toggle vertical mirror flip
    FlipVertical,
    /// Restore from minimized/unfocused state and bring the running window to front
    Focus,
    /// Switch reader view mode (`single`, `dual`, `vertical`)
    ViewMode { mode: CliViewMode },
    /// Update Manga/Manhwa reader options (RTL, cover split, gap, vertical fit)
    ReaderOptions {
        #[arg(long)]
        rtl: Option<bool>,
        #[arg(long)]
        cover_separate: Option<bool>,
        #[arg(long)]
        gap: Option<u16>,
        #[arg(long)]
        manhwa_fit: Option<CliManhwaFitMode>,
    },
    /// Set live adaptive I/O mode (`auto`, `fast`, `conservative`, `manual`)
    IoMode { mode: CliIoMode },
    /// Inspect or idempotently set GUI Filmstrip visibility (`--visible true|false`)
    Filmstrip {
        #[arg(long)]
        visible: Option<bool>,
        #[arg(long)]
        clear_cache: bool,
    },
    /// Offline management for Viewer's independent `config.json`
    Config {
        #[command(subcommand)]
        sub: ConfigSub,
    },
    /// Debug & inspection operations (screenshot, ui-tree, inspect, action)
    Debug {
        #[command(subcommand)]
        sub: DebugSub,
    },
    /// Read structured JSONL log lines from instance log directory
    Logs {
        #[arg(long, default_value_t = 50)]
        last: usize,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Inspect startup milestones or request trace
    Trace {
        #[command(subcommand)]
        sub: TraceSub,
    },
    /// Export or replay command journals
    Journal {
        #[command(subcommand)]
        sub: JournalSub,
    },
    /// Run JSON/JSONL automation scenarios over IPC
    Automation {
        #[command(subcommand)]
        sub: AutomationSub,
    },
    /// Run MCP JSON-RPC 2.0 server over stdio bridged to the running instance
    Mcp,
    /// Discover and run viewer plugins through the shared core pipeline
    Plugin {
        #[command(subcommand)]
        sub: PluginSub,
    },
    /// Build, undo, redo, or reset the non-destructive Quick Edit stack
    Edit {
        #[command(subcommand)]
        sub: EditSub,
    },
    /// Export the current image (edits baked in) to a file; `.pdf` renders a PDF page
    Export {
        #[arg(long)]
        output: PathBuf,
        /// Override the container format (default: from the `--output` extension)
        #[arg(long, value_enum)]
        format: Option<CliExportFormat>,
        /// JPEG / WebP quality (`10..=100`)
        #[arg(long, default_value_t = 90)]
        quality: u8,
        #[command(flatten)]
        edit: QuickEditArgs,
        #[command(flatten)]
        pdf: PdfLayoutArgs,
    },
    /// Render the current image to PDF and submit it to a CUPS queue via `lp`
    Print {
        /// CUPS queue name (default: the system default printer)
        #[arg(long)]
        printer: Option<String>,
        /// Keep the generated PDF at this path instead of a temp file
        #[arg(long)]
        pdf_path: Option<PathBuf>,
        #[command(flatten)]
        edit: QuickEditArgs,
        #[command(flatten)]
        pdf: PdfLayoutArgs,
    },
    /// List CUPS print destinations discovered via `lpstat`
    Printers {
        #[arg(long)]
        refresh: bool,
    },
    /// Request clean cooperative shutdown of the running instance
    Quit,
}

#[derive(Debug, Subcommand)]
enum EditSub {
    /// Append one rotate step (`90`, `180`, or `270` degrees clockwise)
    Rotate { degrees: u16 },
    /// Append one mirror step
    Flip { axis: CliFlipAxis },
    /// Append one normalized crop step (`x,y,w,h` in `0..1`)
    Crop { rect: String },
    /// Append one absolute resize step (`WxH`)
    Resize {
        size: String,
        #[arg(long, value_enum)]
        resample: Option<CliResample>,
    },
    /// Undo the last committed step
    Undo,
    /// Redo the last undone step
    Redo,
    /// Clear the stack and the redo tail
    Reset,
    /// Apply a full `ViewerEditRequest` JSON file as the new stack
    Apply {
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum PluginSub {
    /// List plugins targeting Viewer with availability, hooks, params, contributions, and search dirs
    List {
        #[arg(long)]
        refresh: bool,
    },
    /// Invoke a Viewer plugin action (whole-image or normalized 0..1 `--rect` region)
    Run {
        /// Plugin identifier (e.g. `photon.ocr-translate`)
        plugin: String,
        /// Action id inside the plugin (default: `run`)
        #[arg(long, default_value = "run")]
        action: String,
        /// Optional explicit hook override
        #[arg(long)]
        hook: Option<String>,
        /// Optional contributed panel id
        #[arg(long)]
        panel: Option<String>,
        /// Optional normalized source rectangle as `x,y,w,h` (`0..1`)
        #[arg(long)]
        rect: Option<String>,
        /// Parameter override as `key=value` (repeatable)
        #[arg(long = "param", value_name = "KEY=VALUE")]
        params: Vec<String>,
        /// Optional existing region id to retry in place
        #[arg(long)]
        target_region_id: Option<String>,
        /// Return immediately after queueing instead of waiting for the result
        #[arg(long)]
        no_wait: bool,
    },
    /// Cancel an active plugin job (`--job-id` and `--plugin` optional)
    Cancel {
        #[arg(long)]
        job_id: Option<String>,
        #[arg(long)]
        plugin: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigSub {
    /// Print resolved per-app `config.json` and per-instance `ui_state.json` paths
    Path,
    /// Print effective sanitized `ViewerConfig` JSON
    Show {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Write a clean default `config.json` for this app/profile
    Init {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    /// Validate a `config.json` file against `ViewerConfig` bounds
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
        /// Wait until visible Filmstrip thumbnails settle before capturing the framebuffer
        #[arg(long)]
        wait_thumbnails: bool,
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
enum TraceSub {
    Startup,
    Request {
        #[arg(long)]
        id: String,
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
    Run { scenario: PathBuf },
}

type Req = IpcRequest<ViewerCommand, ViewerQuery>;
type Resp = IpcResponse<ViewerEvent>;

fn resolve_paths(cli: &Cli) -> Result<(AppIdentity, AppPaths), String> {
    let branding = AppBranding::simple(
        VIEWER_APP_SLUG,
        VIEWER_APP_ID_BASE,
        VIEWER_DISPLAY_NAME,
        VIEWER_ENV_PREFIX,
    );
    resolve_app_identity(
        branding,
        cli.profile.as_deref(),
        cli.sandbox_dir.clone(),
        Some(&cli.instance),
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
    )
}

fn active_config_path(paths: &AppPaths, explicit: Option<&Path>) -> PathBuf {
    resolve_app_config_path(paths, VIEWER_ENV_PREFIX, explicit)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let compact = !cli.pretty;
    let (identity, paths) = match resolve_paths(&cli) {
        Ok(pair) => pair,
        Err(err) => {
            print_json(
                &serde_json::to_value(ProtocolError::new("invalid_identity", err))
                    .unwrap_or_default(),
                compact,
            );
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = run(&cli, &identity, &paths, compact).await {
        let _ = err;
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Extract the JSON payload of a successful IPC response, or the raw error text.
fn resp_state_json(resp: &Resp) -> Option<Value> {
    match resp {
        IpcResponse::Query { data } => Some(data.clone()),
        _ => serde_json::to_value(resp).ok(),
    }
}

fn plugin_dispatch_queued(resp: &Resp) -> bool {
    matches!(
        resp,
        IpcResponse::Command { response } if response.ok && response.data.is_some()
    )
}

async fn wait_plugin_result_keep_response(
    cli: &Cli,
    socket: &Path,
    resp: IpcResponse<ViewerEvent>,
    compact: bool,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + Duration::from_millis(cli.timeout_ms.max(30_000));
    loop {
        let poll = send_req(
            socket,
            &Req::Query {
                query: ViewerQuery::State,
            },
            cli.timeout_ms,
        )
        .await
        .map_err(|e| emit_client_err("ipc_error", e, compact))?;
        let terminal = resp_state_json(&poll).is_some_and(|state| {
            state
                .get("active_plugin_job")
                .and_then(|job| job.get("status"))
                .and_then(Value::as_str)
                .is_some_and(|s| matches!(s, "done" | "failed" | "cancelled"))
        });
        if terminal || std::time::Instant::now() >= deadline {
            return print_ipc_response(&resp, compact);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn parse_cli_params(
    raw_params: &[String],
) -> Result<std::collections::BTreeMap<String, Value>, String> {
    let mut map = std::collections::BTreeMap::new();
    for raw in raw_params {
        let Some((k, v)) = raw.split_once('=') else {
            return Err(format!("invalid --param '{raw}': expected KEY=VALUE"));
        };
        let val = serde_json::from_str::<Value>(v).unwrap_or_else(|_| Value::String(v.to_owned()));
        map.insert(k.trim().to_owned(), val);
    }
    Ok(map)
}

/// Parse `x,y,w,h` into a normalized source rectangle (`0..1`).
fn parse_region_rect(raw: &str) -> Result<(f32, f32, f32, f32), String> {
    let parts: Vec<f32> = raw
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid --rect '{raw}': expected 4 floats 'x,y,w,h'"))?;
    if parts.len() != 4 {
        return Err(format!(
            "invalid --rect '{raw}': expected 4 values 'x,y,w,h', got {}",
            parts.len()
        ));
    }
    let (x, y, w, h) = (parts[0], parts[1], parts[2], parts[3]);
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || w <= 0.0
        || h <= 0.0
        || x + w > 1.000_1
        || y + h > 1.000_1
    {
        return Err(format!(
            "invalid --rect '{raw}': rectangle must be inside 0..1 with positive size"
        ));
    }
    Ok((x, y, w, h))
}

async fn send_req(socket: &Path, req: &Req, timeout_ms: u64) -> Result<Resp, String> {
    let total = Duration::from_millis(timeout_ms.clamp(50, 60_000));
    let connect = total.min(Duration::from_secs(2));
    send_once_timeout(socket, req, connect, total).await
}

fn emit_client_err(code: &str, message: String, compact: bool) -> String {
    print_json(
        &serde_json::to_value(ProtocolError::new(code, &message)).unwrap_or_default(),
        compact,
    );
    message
}

async fn dispatch_cmd(
    cli: &Cli,
    socket: &Path,
    cmd: ViewerCommand,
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

/// Dispatch `command` then read `query`, printing only the query response (keeps stdout a
/// single JSON document for automation).
async fn dispatch_and_query(
    cli: &Cli,
    socket: &Path,
    command: ViewerCommand,
    query: ViewerQuery,
    compact: bool,
) -> Result<IpcResponse<ViewerEvent>, String> {
    let mut env = Envelope::new(next_req_id("cli"), ClientKind::Cli, command);
    env.expected_revision = cli.expected_revision;
    env.idempotency_key = cli.idempotency_key.clone();
    let ack = send_req(socket, &Req::Dispatch { envelope: env }, cli.timeout_ms)
        .await
        .map_err(|e| emit_client_err("ipc_error", e, compact))?;
    if let IpcResponse::Command { response } = &ack
        && !response.ok
    {
        return Ok(ack);
    }
    send_req(socket, &Req::Query { query }, cli.timeout_ms)
        .await
        .map_err(|e| emit_client_err("ipc_error", e, compact))
}

/// Parse `x,y,w,h` into a normalized crop op (`0..1`).
fn parse_crop_op(raw: &str) -> Result<ViewerEditOp, String> {
    let parts: Vec<f32> = raw
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid crop rect '{raw}': expected 4 floats 'x,y,w,h'"))?;
    if parts.len() != 4 {
        return Err(format!(
            "invalid crop rect '{raw}': expected 4 values 'x,y,w,h', got {}",
            parts.len()
        ));
    }
    let [x, y, width, height] = [parts[0], parts[1], parts[2], parts[3]];
    if !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
        || width <= 0.0
        || height <= 0.0
        || x + width > 1.0001
        || y + height > 1.0001
    {
        return Err(format!(
            "invalid crop rect '{raw}': values must satisfy 0<=x,y and x+w,y+h<=1"
        ));
    }
    Ok(ViewerEditOp::Crop {
        x,
        y,
        width,
        height,
    })
}

/// Build a PDF layout from MCP call arguments (`paper`/`fit`/`margin_pt`).
fn pdf_layout_from_mcp(args: &Value) -> ViewerPdfLayout {
    let mut layout = ViewerPdfLayout::default();
    match args.get("paper").and_then(Value::as_str) {
        Some("letter") => layout.paper = ViewerPdfPaper::Letter,
        Some("fit_to_image" | "fit-to-image") => layout.paper = ViewerPdfPaper::FitToImage,
        // `a4` (and anything unknown) keeps the default.
        _ => {}
    }
    match args.get("fit").and_then(Value::as_str) {
        Some("cover") => layout.fit = ViewerPdfFit::Cover,
        Some("stretch") => layout.fit = ViewerPdfFit::Stretch,
        // `contain` (and anything unknown) keeps the default.
        _ => {}
    }
    if let Some(margin) = args.get("margin_pt").and_then(Value::as_f64) {
        layout.margin_pt = margin as f32;
    }
    layout.sanitized()
}

/// Parse `WxH` (or `W,H`) into an absolute resize target.
fn parse_resize_target(raw: &str) -> Result<(u32, u32), String> {
    let cleaned = raw.trim().to_ascii_lowercase().replace('x', ",");
    let parts: Vec<u32> = cleaned
        .split(',')
        .map(|p| p.trim().parse::<u32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid resize size '{raw}': expected 'WxH' pixels"))?;
    if parts.len() != 2 || parts[0] == 0 || parts[1] == 0 {
        return Err(format!(
            "invalid resize size '{raw}': expected two positive integers 'WxH'"
        ));
    }
    Ok((parts[0], parts[1]))
}

async fn run(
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
                QueryTarget::State => ViewerQuery::State,
                QueryTarget::NormalizedState => ViewerQuery::NormalizedState,
                QueryTarget::Schema => ViewerQuery::Schema,
                QueryTarget::IoDiagnostics => ViewerQuery::IoDiagnostics,
                QueryTarget::FilmstripStatus => ViewerQuery::FilmstripStatus,
                QueryTarget::ViewportDiagnostics => ViewerQuery::ViewportDiagnostics,
                QueryTarget::Plugins => ViewerQuery::Plugins,
                QueryTarget::Config => ViewerQuery::Config,
                QueryTarget::SupportedFormats => ViewerQuery::SupportedFormats,
                QueryTarget::Edits => ViewerQuery::Edits,
                QueryTarget::PrintDestinations => ViewerQuery::PrintDestinations,
            };
            let resp = send_req(socket, &Req::Query { query }, cli.timeout_ms)
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
            print_ipc_response(&resp, compact)
        }
        SubCmd::Formats => {
            let specs: Vec<Value> = SUPPORTED_IMAGE_SPECS
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "label": s.label,
                        "family": s.family,
                        "extensions": s.extensions,
                        "mime_types": s.mime_types,
                    })
                })
                .collect();
            print_json(
                &json!({
                    "format_count": specs.len(),
                    "extension_count": all_supported_extensions().len(),
                    "formats": specs,
                    "desktop_mime_types": viewer_desktop_mime_string(),
                }),
                compact,
            );
            Ok(())
        }
        SubCmd::Recent { clear } => {
            let recent_path = paths.recent_items_file();
            if *clear {
                let empty = RecentItemsFile::default();
                if recent_path.exists() {
                    empty.save(&recent_path).map_err(|e| {
                        emit_client_err("recent_write_error", e.to_string(), compact)
                    })?;
                }
                print_json(
                    &json!({
                        "ok": true,
                        "cleared": true,
                        "recent_file": recent_path.to_string_lossy(),
                    }),
                    compact,
                );
                return Ok(());
            }
            let recent = RecentItemsFile::load(&recent_path);
            print_json(
                &json!({
                    "recent_file": recent_path.to_string_lossy(),
                    "count": recent.items.len(),
                    "items": recent.items,
                }),
                compact,
            );
            Ok(())
        }
        SubCmd::Open { paths: files } => {
            let cmd = if files.len() == 1 {
                ViewerCommand::Open {
                    path: files[0].clone(),
                }
            } else {
                ViewerCommand::OpenFiles {
                    paths: files.clone(),
                }
            };
            dispatch_cmd(cli, socket, cmd, compact).await
        }
        SubCmd::Select { index } => {
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::SelectIndex { index: *index },
                compact,
            )
            .await
        }
        SubCmd::Next => dispatch_cmd(cli, socket, ViewerCommand::Next, compact).await,
        SubCmd::Previous => dispatch_cmd(cli, socket, ViewerCommand::Previous, compact).await,
        SubCmd::Zoom { zoom } => {
            dispatch_cmd(cli, socket, ViewerCommand::SetZoom { zoom: *zoom }, compact).await
        }
        SubCmd::Pan { dx, dy } => {
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::PanBy { dx: *dx, dy: *dy },
                compact,
            )
            .await
        }
        SubCmd::ActualSize => {
            dispatch_cmd(cli, socket, ViewerCommand::SetActualSize, compact).await
        }
        SubCmd::ResetView => dispatch_cmd(cli, socket, ViewerCommand::ResetView, compact).await,
        SubCmd::RotateLeft => dispatch_cmd(cli, socket, ViewerCommand::RotateLeft, compact).await,
        SubCmd::RotateRight => dispatch_cmd(cli, socket, ViewerCommand::RotateRight, compact).await,
        SubCmd::ResetRotation => {
            dispatch_cmd(cli, socket, ViewerCommand::ResetRotation, compact).await
        }
        SubCmd::FlipHorizontal => {
            dispatch_cmd(cli, socket, ViewerCommand::FlipHorizontal, compact).await
        }
        SubCmd::FlipVertical => {
            dispatch_cmd(cli, socket, ViewerCommand::FlipVertical, compact).await
        }
        SubCmd::Focus => dispatch_cmd(cli, socket, ViewerCommand::FocusWindow, compact).await,
        SubCmd::ViewMode { mode } => {
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::SetViewMode {
                    mode: (*mode).into(),
                },
                compact,
            )
            .await
        }
        SubCmd::ReaderOptions {
            rtl,
            cover_separate,
            gap,
            manhwa_fit,
        } => {
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::SetReaderOptions {
                    manga_rtl: *rtl,
                    manga_cover_separate: *cover_separate,
                    manga_page_gap_pt: *gap,
                    manhwa_fit_mode: manhwa_fit.map(Into::into),
                },
                compact,
            )
            .await
        }
        SubCmd::IoMode { mode } => {
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::SetIoMode {
                    mode: (*mode).into(),
                },
                compact,
            )
            .await
        }
        SubCmd::Filmstrip {
            visible,
            clear_cache,
        } => {
            if *clear_cache {
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::GuiAction(GuiActionRequest {
                            request_id: next_req_id("strip-clear"),
                            target_id: "filmstrip".to_owned(),
                            action: "clear_cache".to_owned(),
                            timeout_ms: cli.timeout_ms,
                        }),
                    },
                    cli.timeout_ms.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                return print_ipc_response(&resp, compact);
            }
            if let Some(vis) = visible {
                let action = if *vis {
                    "set_visible:true"
                } else {
                    "set_visible:false"
                };
                let resp = send_req(
                    socket,
                    &Req::Debug {
                        request: DebugRequest::GuiAction(GuiActionRequest {
                            request_id: next_req_id("strip-vis"),
                            target_id: "filmstrip".to_owned(),
                            action: action.to_owned(),
                            timeout_ms: cli.timeout_ms,
                        }),
                    },
                    cli.timeout_ms.saturating_add(1_000),
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            } else {
                let resp = send_req(
                    socket,
                    &Req::Query {
                        query: ViewerQuery::FilmstripStatus,
                    },
                    cli.timeout_ms,
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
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
                        "ui_state_file": paths.ui_state_file().to_string_lossy(),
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
                    "viewer_config",
                    |loaded: ViewerConfig| {
                        let clean = loaded.clone().sanitized();
                        let changed = clean != loaded;
                        (clean, changed)
                    },
                    ViewerConfig::default,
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
                        format!(
                            "config file {} already exists (pass --force to overwrite)",
                            target.display()
                        ),
                        compact,
                    ));
                }
                let default_cfg = ViewerConfig::default();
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
                let parsed: ViewerConfig = serde_json::from_str(&raw)
                    .map_err(|e| emit_client_err("invalid_config_json", e.to_string(), compact))?;
                let sanitized = parsed.clone().sanitized();
                let clamped = sanitized != parsed;
                print_json(
                    &json!({
                        "ok": true,
                        "config_file": target.to_string_lossy(),
                        "clamped_out_of_range_values": clamped,
                        "effective_config": sanitized,
                    }),
                    compact,
                );
                Ok(())
            }
        },
        SubCmd::Debug { sub } => match sub {
            DebugSub::Screenshot {
                output,
                min_revision,
                min_generation,
                wait_thumbnails,
                timeout_ms,
            } => {
                let req_timeout = timeout_ms.unwrap_or(cli.timeout_ms);
                let req = ScreenshotRequest {
                    request_id: next_req_id("shot"),
                    target_window: if *wait_thumbnails {
                        Some(SCREENSHOT_WAIT_THUMBS_TAG.to_owned())
                    } else {
                        None
                    },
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
        SubCmd::Logs { last, request_id } => {
            let entries = read_jsonl_logs(
                &paths.log_dir,
                VIEWER_LOG_PREFIX,
                Some(*last),
                request_id.as_deref(),
            )
            .map_err(|e| emit_client_err("log_read_error", e.to_string(), compact))?;
            print_json(
                &json!({ "count": entries.len(), "entries": entries }),
                compact,
            );
            Ok(())
        }
        SubCmd::Trace { sub } => match sub {
            TraceSub::Startup => {
                let resp = send_req(socket, &Req::Status, cli.timeout_ms)
                    .await
                    .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                if let IpcResponse::Status { status } = resp {
                    print_json(
                        &json!({
                            "app_id": status.app_id,
                            "instance_id": status.instance_id,
                            "mode": status.mode,
                            "boot_id": status.boot_id,
                            "readiness": status.readiness,
                        }),
                        compact,
                    );
                    Ok(())
                } else {
                    print_ipc_response(&resp, compact)
                }
            }
            TraceSub::Request { id } => {
                let entries =
                    read_jsonl_logs(&paths.log_dir, VIEWER_LOG_PREFIX, None, Some(id.as_str()))
                        .map_err(|e| emit_client_err("log_read_error", e.to_string(), compact))?;
                print_json(
                    &json!({ "request_id": id, "count": entries.len(), "entries": entries }),
                    compact,
                );
                Ok(())
            }
        },
        SubCmd::Journal { sub } => match sub {
            JournalSub::Export { output } => {
                let lines: Vec<String> =
                    match send_req(socket, &Req::JournalExport, cli.timeout_ms).await {
                        Ok(IpcResponse::JournalRecords { records }) => records
                            .iter()
                            .filter_map(|v| serde_json::to_string(v).ok())
                            .collect(),
                        _ => {
                            let jf = paths.journal_file();
                            if !jf.is_file() {
                                Vec::new()
                            } else {
                                let content = fs::read_to_string(&jf).map_err(|e| {
                                    emit_client_err("journal_read_error", e.to_string(), compact)
                                })?;
                                content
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
                    &json!({
                        "ok": true,
                        "records": lines.len(),
                        "output": output.to_string_lossy(),
                    }),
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
                let parsed = parse_scenario::<ViewerCommand, ViewerQuery>(&raw)
                    .map_err(|e| emit_client_err("scenario_parse_error", e, compact))?;
                let report = run_scenario_over_ipc::<ViewerCommand, ViewerQuery, ViewerEvent>(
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
        SubCmd::Plugin { sub } => match sub {
            PluginSub::List { refresh } => {
                // Dispatch the discovery command but print only the catalog: stdout stays a
                // single JSON document so scripts can pipe `plugin list` directly.
                let mut env = Envelope::new(
                    next_req_id("cli"),
                    ClientKind::Cli,
                    ViewerCommand::PluginList { refresh: *refresh },
                );
                env.expected_revision = cli.expected_revision;
                env.idempotency_key = cli.idempotency_key.clone();
                let ack = send_req(socket, &Req::Dispatch { envelope: env }, cli.timeout_ms)
                    .await
                    .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                if let IpcResponse::Command { response } = &ack
                    && !response.ok
                {
                    return print_ipc_response(&ack, compact);
                }
                let resp = send_req(
                    socket,
                    &Req::Query {
                        query: ViewerQuery::Plugins,
                    },
                    cli.timeout_ms,
                )
                .await
                .map_err(|e| emit_client_err("ipc_error", e, compact))?;
                print_ipc_response(&resp, compact)
            }
            PluginSub::Run {
                plugin,
                action,
                hook,
                panel,
                rect,
                params,
                target_region_id,
                no_wait,
            } => {
                let region = if let Some(raw_rect) = rect {
                    let (x, y, width, height) = parse_region_rect(raw_rect)?;
                    Some(ViewerRegionSelection {
                        x,
                        y,
                        width,
                        height,
                        layout: "single".to_owned(),
                        canvas_x: 0.0,
                        canvas_y: 0.0,
                        canvas_width: 0.0,
                        canvas_height: 0.0,
                    })
                } else {
                    None
                };
                let parsed_params = parse_cli_params(params)
                    .map_err(|e| emit_client_err("invalid_param", e, compact))?;
                let request = ViewerPluginActionRequest {
                    plugin_id: plugin.clone(),
                    action_id: action.clone(),
                    hook: hook.clone(),
                    panel_id: panel.clone(),
                    params: parsed_params,
                    region,
                    target_region_id: target_region_id.clone(),
                    preview: false,
                }
                .sanitized();
                let resp = {
                    let mut env = Envelope::new(
                        next_req_id("cli"),
                        ClientKind::Cli,
                        ViewerCommand::InvokePluginAction { request },
                    );
                    env.expected_revision = cli.expected_revision;
                    env.idempotency_key = cli.idempotency_key.clone();
                    send_req(socket, &Req::Dispatch { envelope: env }, cli.timeout_ms)
                        .await
                        .map_err(|e| emit_client_err("ipc_error", e, compact))?
                };
                if *no_wait || !plugin_dispatch_queued(&resp) {
                    return print_ipc_response(&resp, compact);
                }
                wait_plugin_result_keep_response(cli, socket, resp, compact).await
            }
            PluginSub::Cancel { job_id, plugin } => {
                dispatch_cmd(
                    cli,
                    socket,
                    ViewerCommand::CancelPluginJob {
                        job_id: job_id.clone(),
                        plugin_id: plugin.clone(),
                    },
                    compact,
                )
                .await
            }
        },
        SubCmd::Edit { sub } => {
            let command = match sub {
                EditSub::Rotate { degrees } => {
                    if !matches!(degrees, 0 | 90 | 180 | 270) {
                        return Err(emit_client_err(
                            "invalid_edit",
                            format!("invalid rotate {degrees}: expected 90, 180, or 270"),
                            compact,
                        ));
                    }
                    ViewerCommand::ApplyEditStep {
                        op: ViewerEditOp::Rotate {
                            quarters: (degrees / 90) as u8,
                        },
                    }
                }
                EditSub::Flip { axis } => ViewerCommand::ApplyEditStep {
                    op: match axis {
                        CliFlipAxis::Horizontal => ViewerEditOp::FlipHorizontal,
                        CliFlipAxis::Vertical => ViewerEditOp::FlipVertical,
                    },
                },
                EditSub::Crop { rect } => ViewerCommand::ApplyEditStep {
                    op: parse_crop_op(rect)
                        .map_err(|e| emit_client_err("invalid_edit", e, compact))?,
                },
                EditSub::Resize { size, resample } => {
                    let (width, height) = parse_resize_target(size)
                        .map_err(|e| emit_client_err("invalid_edit", e, compact))?;
                    ViewerCommand::ApplyEditStep {
                        op: ViewerEditOp::Resize {
                            width,
                            height,
                            resample: resample.unwrap_or(CliResample::Bilinear).into(),
                            pad_rgba: None,
                        },
                    }
                }
                EditSub::Undo => ViewerCommand::UndoEdit,
                EditSub::Redo => ViewerCommand::RedoEdit,
                EditSub::Reset => ViewerCommand::ResetEdits,
                EditSub::Apply { file } => {
                    let raw = fs::read_to_string(file).map_err(|e| {
                        emit_client_err("edit_request_read_error", e.to_string(), compact)
                    })?;
                    let request: ViewerEditRequest = serde_json::from_str(&raw).map_err(|e| {
                        emit_client_err("edit_request_parse_error", e.to_string(), compact)
                    })?;
                    ViewerCommand::ApplyEdits { request }
                }
            };
            dispatch_cmd(cli, socket, command, compact).await
        }
        SubCmd::Export {
            output,
            format,
            quality,
            edit,
            pdf,
        } => {
            let edits = edit
                .resolve()
                .map_err(|e| emit_client_err("invalid_edit", e, compact))?;
            let format = match format {
                Some(format) => ViewerExportFormat::from(*format),
                None => ViewerExportFormat::from_path(output),
            };
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::ExportImage {
                    request: ViewerExportRequest {
                        path: output.to_string_lossy().into_owned(),
                        format,
                        quality: *quality,
                        options: ViewerExportOptions::default(),
                        layout: pdf.resolve(),
                        edits,
                    },
                },
                compact,
            )
            .await
        }
        SubCmd::Print {
            printer,
            pdf_path,
            edit,
            pdf,
        } => {
            let edits = edit
                .resolve()
                .map_err(|e| emit_client_err("invalid_edit", e, compact))?;
            dispatch_cmd(
                cli,
                socket,
                ViewerCommand::PrintImage {
                    request: ViewerPrintRequest {
                        printer: printer.clone(),
                        pdf_path: pdf_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                        layout: pdf.resolve(),
                        edits,
                        pages: None,
                    },
                },
                compact,
            )
            .await
        }
        SubCmd::Printers { refresh } => {
            let resp = dispatch_and_query(
                cli,
                socket,
                ViewerCommand::PrintDestinations { refresh: *refresh },
                ViewerQuery::PrintDestinations,
                compact,
            )
            .await?;
            print_ipc_response(&resp, compact)
        }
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
            "photon-image-viewer-headless",
            "photon-image-viewer-headless-dev",
        ] {
            let sibling = dir.join(candidate);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("photon-image-viewer-headless")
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
            name: "viewer_status".to_owned(),
            description: "Query instance readiness, mode, revision, and capabilities".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "viewer_capabilities".to_owned(),
            description: "Return CapabilitySet of the attached viewer instance".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "viewer_query".to_owned(),
            description: "Query domain state, normalized_state, io_diagnostics, filmstrip_status, viewport_diagnostics, config, or schema".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": ["state", "normalized_state", "io_diagnostics", "filmstrip_status", "viewport_diagnostics", "plugins", "edits", "print_destinations", "config", "supported_formats", "schema"]
                    }
                }
            }),
        },
        McpToolDef {
            name: "viewer_dispatch".to_owned(),
            description: "Dispatch a typed ViewerCommand envelope".to_owned(),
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
            name: "viewer_filmstrip".to_owned(),
            description: "Inspect or idempotently set GUI filmstrip visibility (returns Unsupported on headless)".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "visible": { "type": "boolean" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_screenshot".to_owned(),
            description: "Capture real GUI viewport screenshot (returns Unsupported on headless)"
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "min_revision": { "type": "integer" },
                    "min_generation": { "type": "integer" },
                    "wait_thumbnails": { "type": "boolean" },
                    "timeout_ms": { "type": "integer" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_ui_tree".to_owned(),
            description:
                "Inspect semantic UI tree of the GUI window (returns Unsupported on headless)"
                    .to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "viewer_diagnostics".to_owned(),
            description: "Inspect status, recent errors, journal, and artifact paths".to_owned(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        McpToolDef {
            name: "viewer_plugins".to_owned(),
            description: "List discovered region plugins (lazy discovery; refresh re-reads manifests)".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "refresh": { "type": "boolean" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_plugin_action".to_owned(),
            description: "Run or cancel any Viewer plugin action (whole-image or normalized 0..1 rect)".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["run", "cancel"] },
                    "plugin_id": { "type": "string" },
                    "action_id": { "type": "string" },
                    "hook": { "type": "string" },
                    "panel_id": { "type": "string" },
                    "rect": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "width": { "type": "number" },
                            "height": { "type": "number" }
                        }
                    },
                    "params": { "type": "object" },
                    "target_region_id": { "type": "string" },
                    "job_id": { "type": "string" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_edit".to_owned(),
            description: "Build, undo, redo, or reset the non-destructive Quick Edit stack (rotate / flip / crop / resize)".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["rotate", "flip", "crop", "resize", "undo", "redo", "reset", "apply"]
                    },
                    "degrees": { "type": "integer", "description": "Clockwise rotation for 'rotate' (90/180/270)" },
                    "axis": { "type": "string", "enum": ["horizontal", "vertical"] },
                    "rect": {
                        "type": "object",
                        "description": "Normalized 0..1 crop rect",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "width": { "type": "number" },
                            "height": { "type": "number" }
                        }
                    },
                    "size": {
                        "type": "object",
                        "description": "Absolute resize target in pixels",
                        "properties": {
                            "width": { "type": "integer" },
                            "height": { "type": "integer" }
                        }
                    },
                    "resample": {
                        "type": "string",
                        "enum": ["nearest", "bilinear", "bicubic", "gaussian", "lanczos"]
                    },
                    "request": { "type": "object", "description": "Full ViewerEditRequest for 'apply'" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_export".to_owned(),
            description: "Export the current image with edits baked in; a .pdf path renders a PDF page".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["output"],
                "properties": {
                    "output": { "type": "string" },
                    "format": {
                        "type": "string",
                        "enum": ["png", "jpeg", "webp", "tiff", "bmp", "tga", "qoi", "pdf"]
                    },
                    "quality": { "type": "integer" },
                    "edits": { "type": "object", "description": "ViewerEditRequest" },
                    "paper": { "type": "string", "enum": ["a4", "letter", "fit_to_image"] },
                    "fit": { "type": "string", "enum": ["contain", "cover", "stretch"] },
                    "margin_pt": { "type": "number" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_print".to_owned(),
            description: "Render the current image to PDF and submit it to a CUPS queue via lp".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "printer": { "type": "string" },
                    "pdf_path": { "type": "string" },
                    "edits": { "type": "object", "description": "ViewerEditRequest" },
                    "paper": { "type": "string", "enum": ["a4", "letter", "fit_to_image"] },
                    "fit": { "type": "string", "enum": ["contain", "cover", "stretch"] },
                    "margin_pt": { "type": "number" }
                }
            }),
        },
        McpToolDef {
            name: "viewer_printers".to_owned(),
            description: "List CUPS destinations discovered via lpstat (refresh re-reads the queues)".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "refresh": { "type": "boolean" } }
            }),
        },
        window_resize_tool_def("viewer_resize_window"),
        window_control_tool_def("viewer_window_control"),
    ];

    let config = McpServerConfig {
        server_name: "photon-image-viewerctl".to_owned(),
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
    };

    serve_mcp_stdio(config, tools, move |name, args| {
        let sock = socket.clone();
        async move {
            match name.as_str() {
                "viewer_status" => mcp_ipc_result(send_req(&sock, &Req::Status, timeout_ms).await),
                "viewer_capabilities" => {
                    mcp_ipc_result(send_req(&sock, &Req::Capabilities, timeout_ms).await)
                }
                "viewer_query" => {
                    let q = match args
                        .get("target")
                        .and_then(Value::as_str)
                        .unwrap_or("state")
                    {
                        "normalized_state" => ViewerQuery::NormalizedState,
                        "io_diagnostics" => ViewerQuery::IoDiagnostics,
                        "filmstrip_status" => ViewerQuery::FilmstripStatus,
                        "viewport_diagnostics" => ViewerQuery::ViewportDiagnostics,
                        "plugins" => ViewerQuery::Plugins,
                        "edits" => ViewerQuery::Edits,
                        "print_destinations" => ViewerQuery::PrintDestinations,
                        "config" => ViewerQuery::Config,
                        "supported_formats" => ViewerQuery::SupportedFormats,
                        "schema" => ViewerQuery::Schema,
                        _ => ViewerQuery::State,
                    };
                    mcp_ipc_result(send_req(&sock, &Req::Query { query: q }, timeout_ms).await)
                }
                "viewer_dispatch" => {
                    let Some(cmd_val) = args.get("command").cloned() else {
                        return mcp_text_result("missing 'command' object".to_owned(), true);
                    };
                    let cmd: ViewerCommand = match serde_json::from_value(cmd_val) {
                        Ok(c) => c,
                        Err(e) => {
                            return mcp_text_result(format!("invalid ViewerCommand: {e}"), true);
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
                "viewer_filmstrip" => {
                    if let Some(vis) = args.get("visible").and_then(Value::as_bool) {
                        let action = if vis {
                            "set_visible:true"
                        } else {
                            "set_visible:false"
                        };
                        mcp_ipc_result(
                            send_req(
                                &sock,
                                &Req::Debug {
                                    request: DebugRequest::GuiAction(GuiActionRequest {
                                        request_id: next_req_id("mcp-strip"),
                                        target_id: "filmstrip".to_owned(),
                                        action: action.to_owned(),
                                        timeout_ms,
                                    }),
                                },
                                timeout_ms.saturating_add(1_000),
                            )
                            .await,
                        )
                    } else {
                        mcp_ipc_result(
                            send_req(
                                &sock,
                                &Req::Query {
                                    query: ViewerQuery::FilmstripStatus,
                                },
                                timeout_ms,
                            )
                            .await,
                        )
                    }
                }
                "viewer_plugins" => {
                    if args
                        .get("refresh")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        let cmd = ViewerCommand::PluginList { refresh: true };
                        let env = Envelope::new(next_req_id("mcp-plugins"), ClientKind::Mcp, cmd);
                        if let Err(e) =
                            send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await
                        {
                            return mcp_text_result(e, true);
                        }
                    }
                    mcp_ipc_result(
                        send_req(
                            &sock,
                            &Req::Query {
                                query: ViewerQuery::Plugins,
                            },
                            timeout_ms,
                        )
                        .await,
                    )
                }
                "viewer_plugin_action" => {
                    let action = args.get("action").and_then(Value::as_str).unwrap_or("run");
                    let plugin_id = args
                        .get("plugin_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    if action == "cancel" {
                        let cmd = ViewerCommand::CancelPluginJob {
                            job_id: args
                                .get("job_id")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            plugin_id,
                        };
                        let env = Envelope::new(next_req_id("mcp-plugin"), ClientKind::Mcp, cmd);
                        return mcp_ipc_result(
                            send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await,
                        );
                    }
                    let Some(plugin_id) = plugin_id else {
                        return mcp_text_result(
                            "viewer_plugin_action requires 'plugin_id' when action is 'run'"
                                .to_owned(),
                            true,
                        );
                    };
                    let region = args.get("rect").map(|rect| {
                        let num = |key: &str, default: f32| {
                            rect.get(key)
                                .and_then(Value::as_f64)
                                .map(|v| v as f32)
                                .unwrap_or(default)
                        };
                        ViewerRegionSelection {
                            x: num("x", 0.0),
                            y: num("y", 0.0),
                            width: num("width", 1.0),
                            height: num("height", 1.0),
                            layout: "single".to_owned(),
                            canvas_x: 0.0,
                            canvas_y: 0.0,
                            canvas_width: 0.0,
                            canvas_height: 0.0,
                        }
                    });
                    let request = ViewerPluginActionRequest {
                        plugin_id,
                        action_id: args
                            .get("action_id")
                            .and_then(Value::as_str)
                            .unwrap_or("run")
                            .to_owned(),
                        hook: args.get("hook").and_then(Value::as_str).map(str::to_owned),
                        panel_id: args
                            .get("panel_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        params: args
                            .get("params")
                            .and_then(Value::as_object)
                            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                            .unwrap_or_default(),
                        region,
                        target_region_id: args
                            .get("target_region_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        preview: false,
                    }
                    .sanitized();
                    let cmd = ViewerCommand::InvokePluginAction { request };
                    let env = Envelope::new(next_req_id("mcp-plugin"), ClientKind::Mcp, cmd);
                    mcp_ipc_result(
                        send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await,
                    )
                }
                "viewer_edit" => {
                    let action = args.get("action").and_then(Value::as_str).unwrap_or("undo");
                    let command = match action {
                        "rotate" => {
                            let degrees = args.get("degrees").and_then(Value::as_u64).unwrap_or(90);
                            if !matches!(degrees, 90 | 180 | 270) {
                                return mcp_text_result(
                                    format!("invalid degrees {degrees}: expected 90, 180, or 270"),
                                    true,
                                );
                            }
                            ViewerCommand::ApplyEditStep {
                                op: ViewerEditOp::Rotate {
                                    quarters: (degrees / 90) as u8,
                                },
                            }
                        }
                        "flip" => ViewerCommand::ApplyEditStep {
                            op: match args
                                .get("axis")
                                .and_then(Value::as_str)
                                .unwrap_or("horizontal")
                            {
                                "vertical" => ViewerEditOp::FlipVertical,
                                _ => ViewerEditOp::FlipHorizontal,
                            },
                        },
                        "crop" => {
                            let rect = args.get("rect").cloned().unwrap_or_default();
                            let num = |key: &str, default: f32| {
                                rect.get(key)
                                    .and_then(Value::as_f64)
                                    .map(|v| v as f32)
                                    .unwrap_or(default)
                            };
                            ViewerCommand::ApplyEditStep {
                                op: ViewerEditOp::Crop {
                                    x: num("x", 0.0),
                                    y: num("y", 0.0),
                                    width: num("width", 1.0),
                                    height: num("height", 1.0),
                                },
                            }
                        }
                        "resize" => {
                            let size = args.get("size").cloned().unwrap_or_default();
                            let dim =
                                |key: &str| size.get(key).and_then(Value::as_u64).map(|v| v as u32);
                            ViewerCommand::ApplyEditStep {
                                op: ViewerEditOp::Resize {
                                    width: dim("width").unwrap_or(1),
                                    height: dim("height").unwrap_or(1),
                                    resample: match args
                                        .get("resample")
                                        .and_then(Value::as_str)
                                        .unwrap_or("bilinear")
                                    {
                                        "nearest" => ViewerResample::Nearest,
                                        "bicubic" => ViewerResample::Bicubic,
                                        "gaussian" => ViewerResample::Gaussian,
                                        "lanczos" => ViewerResample::Lanczos,
                                        _ => ViewerResample::Bilinear,
                                    },
                                    pad_rgba: None,
                                },
                            }
                        }
                        "undo" => ViewerCommand::UndoEdit,
                        "redo" => ViewerCommand::RedoEdit,
                        "reset" => ViewerCommand::ResetEdits,
                        "apply" => {
                            let raw = args.get("request").cloned().unwrap_or_default();
                            match serde_json::from_value::<ViewerEditRequest>(raw) {
                                Ok(request) => ViewerCommand::ApplyEdits { request },
                                Err(e) => {
                                    return mcp_text_result(
                                        format!("invalid ViewerEditRequest: {e}"),
                                        true,
                                    );
                                }
                            }
                        }
                        other => {
                            return mcp_text_result(format!("unknown edit action '{other}'"), true);
                        }
                    };
                    let env = Envelope::new(next_req_id("mcp-edit"), ClientKind::Mcp, command);
                    mcp_ipc_result(
                        send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await,
                    )
                }
                "viewer_export" => {
                    let Some(output) = args.get("output").and_then(Value::as_str) else {
                        return mcp_text_result("missing 'output' path".to_owned(), true);
                    };
                    let path = PathBuf::from(output);
                    let format = match args.get("format").and_then(Value::as_str) {
                        Some("png") => ViewerExportFormat::Png,
                        Some("jpeg" | "jpg") => ViewerExportFormat::Jpeg,
                        Some("webp") => ViewerExportFormat::Webp,
                        Some("tiff" | "tif") => ViewerExportFormat::Tiff,
                        Some("bmp") => ViewerExportFormat::Bmp,
                        Some("tga") => ViewerExportFormat::Tga,
                        Some("qoi") => ViewerExportFormat::Qoi,
                        Some("gif") => ViewerExportFormat::Gif,
                        Some("ico") => ViewerExportFormat::Ico,
                        Some("ppm" | "pnm" | "pam") => ViewerExportFormat::Pnm,
                        Some("hdr") => ViewerExportFormat::Hdr,
                        Some("exr") => ViewerExportFormat::Exr,
                        Some("ff" | "farbfeld") => ViewerExportFormat::Farbfeld,
                        Some("pdf") => ViewerExportFormat::Pdf,
                        _ => ViewerExportFormat::from_path(&path),
                    };
                    let edits = match args.get("edits").cloned() {
                        Some(raw) => match serde_json::from_value::<ViewerEditRequest>(raw) {
                            Ok(request) => request,
                            Err(e) => {
                                return mcp_text_result(
                                    format!("invalid ViewerEditRequest: {e}"),
                                    true,
                                );
                            }
                        },
                        None => ViewerEditRequest::default(),
                    };
                    let request = ViewerExportRequest {
                        path: output.to_owned(),
                        format,
                        quality: args
                            .get("quality")
                            .and_then(Value::as_u64)
                            .unwrap_or(90)
                            .clamp(10, 100) as u8,
                        options: ViewerExportOptions::default(),
                        layout: pdf_layout_from_mcp(&args),
                        edits,
                    };
                    let env = Envelope::new(
                        next_req_id("mcp-export"),
                        ClientKind::Mcp,
                        ViewerCommand::ExportImage { request },
                    );
                    mcp_ipc_result(
                        send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await,
                    )
                }
                "viewer_print" => {
                    let edits = match args.get("edits").cloned() {
                        Some(raw) => match serde_json::from_value::<ViewerEditRequest>(raw) {
                            Ok(request) => request,
                            Err(e) => {
                                return mcp_text_result(
                                    format!("invalid ViewerEditRequest: {e}"),
                                    true,
                                );
                            }
                        },
                        None => ViewerEditRequest::default(),
                    };
                    let request = ViewerPrintRequest {
                        printer: args
                            .get("printer")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        pdf_path: args
                            .get("pdf_path")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        layout: pdf_layout_from_mcp(&args),
                        edits,
                        pages: None,
                    };
                    let env = Envelope::new(
                        next_req_id("mcp-print"),
                        ClientKind::Mcp,
                        ViewerCommand::PrintImage { request },
                    );
                    mcp_ipc_result(
                        send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await,
                    )
                }
                "viewer_printers" => {
                    let refresh = args
                        .get("refresh")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let env = Envelope::new(
                        next_req_id("mcp-printers"),
                        ClientKind::Mcp,
                        ViewerCommand::PrintDestinations { refresh },
                    );
                    if let Err(e) =
                        send_req(&sock, &Req::Dispatch { envelope: env }, timeout_ms).await
                    {
                        return mcp_text_result(e, true);
                    }
                    mcp_ipc_result(
                        send_req(
                            &sock,
                            &Req::Query {
                                query: ViewerQuery::PrintDestinations,
                            },
                            timeout_ms,
                        )
                        .await,
                    )
                }
                "viewer_screenshot" => {
                    let shot_timeout = args
                        .get("timeout_ms")
                        .and_then(Value::as_u64)
                        .unwrap_or(timeout_ms);
                    let wait_thumbs = args
                        .get("wait_thumbnails")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let req = ScreenshotRequest {
                        request_id: next_req_id("mcp-shot"),
                        target_window: if wait_thumbs {
                            Some(SCREENSHOT_WAIT_THUMBS_TAG.to_owned())
                        } else {
                            None
                        },
                        min_revision: args.get("min_revision").and_then(Value::as_u64),
                        min_generation: args.get("min_generation").and_then(Value::as_u64),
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
                "viewer_ui_tree" => mcp_ipc_result(
                    send_req(
                        &sock,
                        &Req::Debug {
                            request: DebugRequest::UiTree { timeout_ms },
                        },
                        timeout_ms.saturating_add(1_000),
                    )
                    .await,
                ),
                "viewer_diagnostics" => mcp_ipc_result(
                    send_req(
                        &sock,
                        &Req::Debug {
                            request: DebugRequest::Inspect,
                        },
                        timeout_ms,
                    )
                    .await,
                ),
                "viewer_resize_window" => {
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
                "viewer_window_control" => {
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
