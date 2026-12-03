//! Shared host setup, `(app_id, profile, instance_id)` isolation, independent per-app
//! configuration (`ViewerConfig` / `ViewerUiState`), IPC server wiring, OS signal handling,
//! and cooperative shutdown coordinator for Viewer runners.
//!
//! Zero GUI dependencies — shared identically by `viewer-headless` and `viewer-gui`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use comp_image::DecodeLimits;
use comp_open::decode_uri_or_path;
use fw_ipc::server::{
    DiagnosticsBuilder, DispatchHook, IpcServerControl, JournalExporter, StatusBuilder,
    bind_socket, serve_with_control,
};
use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use fw_observe::{
    DebugRouter, DiagnosticsReport, InstanceStatusReport, LoggingGuard, MilestoneTracker,
    init_jsonl_logging,
};
use fw_protocol::{ClientKind, Envelope, PROTOCOL_VERSION};
use fw_runtime::{CoreHandle, CoreRuntime, RuntimeOptions};
use fw_shell::{
    InstanceRecord, InstanceRegistrationGuard, acquire_launch_lock, is_socket_alive,
    register_instance,
};
use fw_storage::{
    AppBranding, AppIdentity, AppPaths, DEFAULT_MAX_RECENT_ITEMS, Journal, RecentItemsFile,
    load_json_or_recover, load_sanitized_config, now_ms, resolve_app_config_path,
    resolve_app_identity, save_sanitized_config, write_json_atomically,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use viewer_core::io_admission::VolumeIoGate;
use viewer_core::{
    FilmstripDiagnosticsSlot, GpuMaxTextureSideSlot, RealDirectoryScanner, RepaintHook,
    SharedFrameStore, SharedReaderHub, ViewerCore, ViewerCoreOptions, ViewportDiagnosticsSlot,
    WindowFocusHook,
};
use viewer_protocol::{
    IoModeSetting, VIEWER_APP_ID_BASE, VIEWER_APP_SLUG, VIEWER_DISPLAY_NAME, VIEWER_ENV_PREFIX,
    ViewerCommand, ViewerConfig, ViewerEvent, ViewerQuery, ViewerUiState, WindowInstanceMode,
};

pub const VIEWER_LOG_PREFIX: &str = "viewer.jsonl";

pub fn viewer_branding() -> AppBranding {
    AppBranding::simple(
        VIEWER_APP_SLUG,
        VIEWER_APP_ID_BASE,
        VIEWER_DISPLAY_NAME,
        VIEWER_ENV_PREFIX,
    )
}

pub fn resolve_viewer_identity(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    instance: Option<&str>,
) -> Result<(AppIdentity, AppPaths), String> {
    resolve_app_identity(
        viewer_branding(),
        profile,
        sandbox_dir,
        instance,
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
    )
}

/// Resolve the active `config.json` path following precedence:
/// explicit `--config` -> `PHOTON_VIEWER_CONFIG` -> per-instance `config.json` (if present)
/// -> shared app `config.json`.
pub fn resolve_viewer_config_path(paths: &AppPaths, explicit_config: Option<&Path>) -> PathBuf {
    resolve_app_config_path(paths, VIEWER_ENV_PREFIX, explicit_config)
}

pub fn load_viewer_config(path: &Path) -> ViewerConfig {
    load_sanitized_config(path, "viewer_config", ViewerConfig::sanitized)
}

pub fn save_viewer_config(cfg: &ViewerConfig, path: &Path) -> std::io::Result<()> {
    save_sanitized_config(cfg, path, ViewerConfig::sanitized)
}

pub fn load_viewer_ui_state(path: &Path, cfg: &ViewerConfig) -> ViewerUiState {
    let fallback_cfg = cfg.clone();
    let (state, _) = load_json_or_recover(
        path,
        "viewer_ui_state",
        |loaded: ViewerUiState| {
            let clean = loaded.clone().sanitized();
            let changed = clean != loaded;
            (clean, changed)
        },
        move || ViewerUiState::from_config_defaults(&fallback_cfg),
    );
    state
}

pub fn save_viewer_ui_state(state: &ViewerUiState, path: &Path) {
    let _ = write_json_atomically(&state.clone().sanitized(), path);
}

fn record_recent_for_command(recent_path: &Path, cmd: &ViewerCommand) {
    let raw_targets: Vec<&str> = match cmd {
        ViewerCommand::Open { path } => vec![path.as_str()],
        ViewerCommand::OpenFiles { paths } => paths.iter().map(String::as_str).collect(),
        _ => return,
    };
    let mut recent = RecentItemsFile::load(recent_path);
    for raw in raw_targets.into_iter().rev() {
        if let Some(decoded) = decode_uri_or_path(raw) {
            recent.record_opened(&decoded.to_string_lossy(), DEFAULT_MAX_RECENT_ITEMS);
        }
    }
    let _ = recent.save(recent_path);
}

/// Outcome when resolving how a new GUI process should claim or reuse an instance slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiLaunchDecision {
    /// Start a live GUI window claiming this `instance_id` (`"default"`, `"win-2"`, ...).
    StartNewWindow(String),
    /// Initial files were forwarded to an already-running GUI instance (`exit 0`).
    ForwardedToRunningInstance,
    /// Single-window mode without initial files detected an already-running instance (`exit 0`).
    AlreadyRunningSingleWindow,
}

/// Request parameters for resolving how a GUI process claims or reuses an instance slot.
pub struct GuiLaunchPolicyRequest<'a> {
    pub profile: Option<&'a str>,
    pub sandbox_dir: Option<PathBuf>,
    pub explicit_instance: Option<&'a str>,
    pub explicit_config: Option<&'a Path>,
    pub force_new_window: bool,
    pub force_reuse_window: bool,
    pub initial_files: &'a [String],
}

/// Resolve Viewer GUI multi-instance vs single-window policy before creating a window.
///
/// Precedence:
/// 1. Explicit `--instance <name>` always binds strictly to `<name>` (never auto-reroutes).
/// 2. CLI `--new-window` / `--reuse-window` override `ViewerConfig.window.instance_mode`.
/// 3. In `MultiWindow` mode, scans pooled slots (`"default"`, `"win-2"`, `"win-3"`, ...) so
///    simultaneous windows stay isolated cleanly without leaking `win-<pid>` directories.
pub fn resolve_gui_launch_decision(
    rt_handle: &tokio::runtime::Handle,
    req: GuiLaunchPolicyRequest<'_>,
) -> Result<GuiLaunchDecision, String> {
    if let Some(inst) = req.explicit_instance {
        return Ok(GuiLaunchDecision::StartNewWindow(inst.to_owned()));
    }

    let (_, default_paths) =
        resolve_viewer_identity(req.profile, req.sandbox_dir.clone(), Some("default"))?;
    let cfg_path = resolve_viewer_config_path(&default_paths, req.explicit_config);
    let viewer_cfg = load_viewer_config(&cfg_path);

    let mode = if req.force_new_window {
        WindowInstanceMode::MultiWindow
    } else if req.force_reuse_window {
        WindowInstanceMode::SingleWindowReuse
    } else {
        viewer_cfg.window.instance_mode
    };

    let target_norm = if !req.force_new_window && req.initial_files.len() == 1 {
        normalize_open_target_path(&req.initial_files[0])
    } else {
        None
    };

    match mode {
        WindowInstanceMode::SingleWindowReuse => {
            if !req.initial_files.is_empty() {
                if let Some(target) = &target_norm
                    && default_paths.socket_path.exists()
                    && is_socket_alive(&default_paths.socket_path)
                    && query_instance_current_path(rt_handle, &default_paths.socket_path).as_deref()
                        == Some(target.as_path())
                    && send_focus_window(rt_handle, &default_paths.socket_path)
                {
                    return Ok(GuiLaunchDecision::ForwardedToRunningInstance);
                }
                if let Some(sock) = try_forward_open_to_running_instance(
                    rt_handle,
                    req.profile,
                    req.sandbox_dir,
                    "default",
                    req.initial_files,
                )? {
                    let _ = send_focus_window(rt_handle, &sock);
                    return Ok(GuiLaunchDecision::ForwardedToRunningInstance);
                }
            } else if default_paths.socket_path.exists()
                && is_socket_alive(&default_paths.socket_path)
            {
                let _ = send_focus_window(rt_handle, &default_paths.socket_path);
                return Ok(GuiLaunchDecision::AlreadyRunningSingleWindow);
            }
            Ok(GuiLaunchDecision::StartNewWindow("default".to_owned()))
        }
        WindowInstanceMode::MultiWindow => {
            // Temporarily disabled: allow opening the same image freely in as many
            // parallel windows as desired instead of focusing the existing window.
            const PREVENT_DUPLICATE_IMAGE_WINDOWS: bool = false;
            let mut first_free: Option<String> = None;
            let slots = std::iter::once("default".to_owned())
                .chain((2..=64u32).map(|slot| format!("win-{slot}")));
            for slot in slots {
                let (_, cand_paths) =
                    resolve_viewer_identity(req.profile, req.sandbox_dir.clone(), Some(&slot))?;
                if cand_paths.socket_path.exists() && is_socket_alive(&cand_paths.socket_path) {
                    if PREVENT_DUPLICATE_IMAGE_WINDOWS
                        && let Some(target) = &target_norm
                        && query_instance_current_path(rt_handle, &cand_paths.socket_path)
                            .as_deref()
                            == Some(target.as_path())
                        && send_focus_window(rt_handle, &cand_paths.socket_path)
                    {
                        return Ok(GuiLaunchDecision::ForwardedToRunningInstance);
                    }
                    continue;
                }
                if first_free.is_none() {
                    first_free = Some(slot);
                    if !PREVENT_DUPLICATE_IMAGE_WINDOWS || target_norm.is_none() {
                        break;
                    }
                }
            }
            Ok(GuiLaunchDecision::StartNewWindow(
                first_free.unwrap_or_else(|| format!("win-{}", std::process::id())),
            ))
        }
    }
}

fn normalize_open_target_path(raw: &str) -> Option<PathBuf> {
    let decoded = decode_uri_or_path(raw)?;
    if decoded.as_os_str().is_empty() || !decoded.is_file() {
        return None;
    }
    std::fs::canonicalize(&decoded).ok().or(Some(decoded))
}

fn query_instance_current_path(
    rt_handle: &tokio::runtime::Handle,
    socket_path: &Path,
) -> Option<PathBuf> {
    let req: IpcRequest<ViewerCommand, ViewerQuery> = IpcRequest::Query {
        query: ViewerQuery::State,
    };
    let resp: Result<IpcResponse<ViewerEvent>, String> = rt_handle.block_on(send_once_timeout(
        socket_path,
        &req,
        Duration::from_millis(200),
        Duration::from_millis(400),
    ));
    match resp {
        Ok(IpcResponse::Query { data, .. }) => {
            let cur = data.get("current_path").and_then(|v| v.as_str())?;
            normalize_open_target_path(cur)
        }
        _ => None,
    }
}

fn read_activation_token_from_env() -> Option<String> {
    for var in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn send_focus_window(rt_handle: &tokio::runtime::Handle, socket_path: &Path) -> bool {
    let activation_token = read_activation_token_from_env();
    let cmd = match activation_token {
        Some(token) => ViewerCommand::ActivateWindow {
            activation_token: Some(token),
        },
        None => ViewerCommand::FocusWindow,
    };
    let env = Envelope::new(format!("focus-{}", now_ms()), ClientKind::Cli, cmd);
    let req: IpcRequest<ViewerCommand, ViewerQuery> = IpcRequest::Dispatch { envelope: env };
    let resp: Result<IpcResponse<ViewerEvent>, String> = rt_handle.block_on(send_once_timeout(
        socket_path,
        &req,
        Duration::from_millis(200),
        Duration::from_millis(500),
    ));
    matches!(resp, Ok(IpcResponse::Command { .. }))
}

/// Fast single-instance IPC file handoff (`open-or-forward`):
/// When a live instance already owns `paths.socket_path` and the user launches the GUI
/// with one or more files/folders/URIs (e.g. double-clicking a `.heic` or `.webp` in the OS
/// File Manager), forward the `Open` / `OpenFiles` command to the running window in `< 2 ms`
/// instead of failing on instance collision or booting a duplicate OpenGL process.
pub fn try_forward_open_to_running_instance(
    rt_handle: &tokio::runtime::Handle,
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    instance: &str,
    files: &[String],
) -> Result<Option<PathBuf>, String> {
    if files.is_empty() {
        return Ok(None);
    }
    let (_identity, paths) = resolve_viewer_identity(profile, sandbox_dir, Some(instance))?;
    if !paths.socket_path.exists() {
        return Ok(None);
    }

    let cmd = if files.len() == 1 {
        ViewerCommand::Open {
            path: files[0].clone(),
        }
    } else {
        ViewerCommand::OpenFiles {
            paths: files.to_vec(),
        }
    };
    let env = Envelope::new(format!("handoff-{}", now_ms()), ClientKind::Cli, cmd);
    let req: IpcRequest<ViewerCommand, ViewerQuery> = IpcRequest::Dispatch { envelope: env };
    let sock = paths.socket_path.clone();

    let res: Result<IpcResponse<ViewerEvent>, String> = rt_handle.block_on(send_once_timeout(
        &sock,
        &req,
        Duration::from_millis(250),
        Duration::from_millis(800),
    ));

    match res {
        Ok(IpcResponse::Command { .. }) => Ok(Some(paths.socket_path)),
        _ => Ok(None),
    }
}

pub struct HostLaunchConfig {
    pub profile: Option<String>,
    pub sandbox_dir: Option<PathBuf>,
    pub instance: String,
    pub mode: String,
    pub config_path: Option<PathBuf>,
    pub max_dimension_override: Option<u32>,
    pub io_mode_override: Option<IoModeSetting>,
    pub initial_files: Vec<String>,
    pub with_stderr_log: bool,
    pub filmstrip_diag: Option<FilmstripDiagnosticsSlot>,
    pub viewport_diag: Option<ViewportDiagnosticsSlot>,
    pub gpu_max_texture_side: Option<GpuMaxTextureSideSlot>,
    pub focus_hook: Option<WindowFocusHook>,
    pub repaint_hook: Option<RepaintHook>,
}

pub struct StartedViewerHost {
    pub identity: AppIdentity,
    pub paths: AppPaths,
    pub config_file_path: PathBuf,
    pub config: ViewerConfig,
    pub limits: DecodeLimits,
    pub io_gate: Arc<VolumeIoGate>,
    pub core: CoreHandle<ViewerCore>,
    pub frames: SharedFrameStore,
    pub reader_hub: SharedReaderHub,
    pub milestones: MilestoneTracker,
    pub journal: Arc<Journal>,
    pub quit_tx: watch::Sender<bool>,
    pub quit_rx: watch::Receiver<bool>,
    ipc_task: JoinHandle<std::io::Result<()>>,
    signal_task: JoinHandle<()>,
    reg_guard: InstanceRegistrationGuard,
    log_guard: Option<LoggingGuard>,
}

impl StartedViewerHost {
    pub fn start_on(
        rt_handle: &tokio::runtime::Handle,
        cfg: HostLaunchConfig,
        debug_router: DebugRouter,
    ) -> Result<Self, String> {
        let milestones = MilestoneTracker::new();
        let (identity, paths) = resolve_viewer_identity(
            cfg.profile.as_deref(),
            cfg.sandbox_dir.clone(),
            Some(&cfg.instance),
        )?;
        paths
            .ensure_runtime_dirs()
            .map_err(|e| format!("failed to prepare runtime directories: {e}"))?;

        let config_file_path = resolve_viewer_config_path(&paths, cfg.config_path.as_deref());
        let mut viewer_cfg = load_viewer_config(&config_file_path);
        if let Some(max_dim) = cfg.max_dimension_override {
            viewer_cfg.decode.max_dimension = max_dim;
            viewer_cfg.decode.max_pixels = u64::from(max_dim) * u64::from(max_dim);
        }
        if let Some(io_mode) = cfg.io_mode_override {
            viewer_cfg.io.mode = io_mode;
        }
        viewer_cfg = viewer_cfg.sanitized();

        let limits = DecodeLimits {
            max_file_bytes: viewer_cfg.decode.max_file_bytes,
            max_dimension: viewer_cfg.decode.max_dimension,
            max_pixels: viewer_cfg.decode.max_pixels,
        };

        // Claim exclusive launch lock across socket check + registration + bind
        let _launch_lock = acquire_launch_lock(&paths.socket_path, Duration::from_secs(3))
            .map_err(|e| format!("failed to acquire launch lock: {e}"))?;

        let record = InstanceRecord::for_identity(&identity, &paths, &cfg.mode);
        let reg_guard =
            register_instance(&paths, &record).map_err(|e| format!("instance collision: {e}"))?;

        let listener = rt_handle
            .block_on(bind_socket(&paths.socket_path))
            .map_err(|e| {
                format!(
                    "failed to bind IPC socket {}: {e}",
                    paths.socket_path.display()
                )
            })?;

        let log_guard = init_jsonl_logging(
            &paths,
            VIEWER_LOG_PREFIX,
            "info,fw=debug,viewer=debug",
            cfg.with_stderr_log,
        )?;

        tracing::info!(
            target: "viewer::startup",
            app_id = %identity.app_id,
            profile = identity.profile.as_str(),
            instance = %identity.instance_id,
            mode = %cfg.mode,
            boot_id = milestones.boot_id(),
            socket = %paths.socket_path.display(),
            config_file = %config_file_path.display(),
            io_mode = viewer_cfg.io.mode.as_str(),
            "starting viewer host"
        );

        let journal = Arc::new(
            Journal::new(
                &paths.journal_dir,
                milestones.boot_id(),
                &identity.app_id,
                &identity.instance_id,
            )
            .map_err(|e| format!("failed to open command journal: {e}"))?,
        );

        let frames = SharedFrameStore::new();
        let reader_hub = SharedReaderHub::new();
        let io_gate = VolumeIoGate::new(viewer_cfg.io.clone());
        let ms_hook = milestones.clone();
        let settled_hook: viewer_core::ContentSettledHook =
            Arc::new(move |generation, maybe_err| {
                let elapsed = ms_hook.mark_content_ready();
                if let Some(err) = maybe_err {
                    ms_hook.record_error(format!("{}: {}", err.code, err.message));
                }
                tracing::info!(
                    target: "viewer::perf",
                    generation,
                    elapsed_ms = elapsed,
                    "content_ready"
                );
            });

        let viewer_core = ViewerCore::with_options(
            ViewerCoreOptions {
                config: viewer_cfg.clone(),
                limits_override: Some(limits),
                io_gate: io_gate.clone(),
                scanner: Arc::new(RealDirectoryScanner),
                filmstrip_diag: cfg.filmstrip_diag,
                viewport_diag: cfg.viewport_diag,
                gpu_max_texture_side: cfg.gpu_max_texture_side,
                focus_hook: cfg.focus_hook,
                reader_hub: Some(reader_hub.clone()),
                repaint_hook: cfg.repaint_hook,
                plugin_snapshot_root: Some(paths.cache_dir.clone()),
            },
            frames.clone(),
            Some(settled_hook),
        );
        let core = CoreRuntime::spawn_on(rt_handle, viewer_core, RuntimeOptions::default());
        let core_ms = milestones.mark_core_ready();
        tracing::info!(target: "viewer::perf", elapsed_ms = core_ms, "core_ready");

        if !cfg.initial_files.is_empty() {
            // Single-file launch uses zero-wait `Open` + background sibling folder scan;
            // explicit multi-file launch uses `OpenFiles` without enumerating parent folders.
            let boot_cmd = if cfg.initial_files.len() == 1 {
                ViewerCommand::Open {
                    path: cfg.initial_files[0].clone(),
                }
            } else {
                ViewerCommand::OpenFiles {
                    paths: cfg.initial_files,
                }
            };
            let env = Envelope::new("boot-open-files", ClientKind::Cli, boot_cmd);
            let core_boot = core.clone();
            let journal_boot = journal.clone();
            let recent_boot = paths.recent_items_file();
            rt_handle.block_on(async move {
                if let Ok(resp) = core_boot.dispatch(env.clone()).await {
                    let _ = journal_boot.record_dispatch(&env, &resp);
                    if resp.ok {
                        record_recent_for_command(&recent_boot, &env.command);
                    }
                }
            });
        } else {
            milestones.mark_content_ready();
        }

        let (quit_tx, quit_rx) = watch::channel(false);

        let id_status = identity.clone();
        let mode_status = cfg.mode.clone();
        let core_status = core.clone();
        let ms_status = milestones.clone();
        let caps_status = debug_router.capabilities().clone();
        let build_status: StatusBuilder = Arc::new(move || {
            let snap = core_status.latest_snapshot();
            InstanceStatusReport {
                app_id: id_status.app_id.clone(),
                display_name: id_status.display_name.clone(),
                profile: id_status.profile.as_str().to_owned(),
                instance_id: id_status.instance_id.clone(),
                mode: mode_status.clone(),
                pid: std::process::id(),
                version: id_status.version.clone(),
                protocol_version: id_status.protocol_version,
                boot_id: ms_status.boot_id().to_owned(),
                revision: snap.revision,
                content_generation: snap.content_generation,
                shutting_down: ms_status.is_shutting_down(),
                readiness: ms_status.snapshot(),
                capabilities: caps_status.clone(),
            }
        });

        let status_for_diag = build_status.clone();
        let ms_diag = milestones.clone();
        let paths_diag = paths.clone();
        let journal_diag = journal.clone();
        let build_diagnostics: DiagnosticsBuilder = Arc::new(move || DiagnosticsReport {
            status: status_for_diag(),
            recent_errors: ms_diag.recent_errors(),
            journal_path: journal_diag
                .path()
                .map(|p| p.to_string_lossy().into_owned()),
            log_dir: paths_diag.log_dir.to_string_lossy().into_owned(),
            screenshot_dir: paths_diag.screenshot_dir.to_string_lossy().into_owned(),
        });

        let journal_hook = journal.clone();
        let ms_err_hook = milestones.clone();
        let recent_hook_path = paths.recent_items_file();
        let on_dispatch_done: DispatchHook<ViewerCommand> = Arc::new(move |env, resp| {
            let _ = journal_hook.record_dispatch(env, resp);
            if resp.ok {
                record_recent_for_command(&recent_hook_path, &env.command);
            }
            if let Some(err) = &resp.error {
                ms_err_hook.record_error(format!("{}: {}", err.code, err.message));
            }
        });

        let journal_export = journal.clone();
        let export_journal: JournalExporter = Arc::new(move || {
            let Some(path) = journal_export.path() else {
                return Ok(Vec::new());
            };
            let records =
                Journal::read_records::<ViewerCommand>(path, None).map_err(|e| e.to_string())?;
            records
                .into_iter()
                .map(|r| serde_json::to_value(r).map_err(|e| e.to_string()))
                .collect()
        });

        let ipc_ctl = IpcServerControl {
            core: core.clone(),
            debug_router: debug_router.clone(),
            build_status,
            build_diagnostics,
            on_dispatch_done: Some(on_dispatch_done),
            export_journal,
            quit_tx: quit_tx.clone(),
        };

        let ipc_task = rt_handle.spawn(serve_with_control(listener, ipc_ctl));
        let control_ms = milestones.mark_control_ready();
        tracing::info!(target: "viewer::perf", elapsed_ms = control_ms, "control_ready");

        let sig_quit = quit_tx.clone();
        let sig_ms = milestones.clone();
        let sig_router = debug_router;
        let sig_gate = io_gate.clone();
        let signal_task = rt_handle.spawn(async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut sigterm = signal(SignalKind::terminate()).ok();
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = async {
                        if let Some(s) = &mut sigterm {
                            let _ = s.recv().await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                }
                sig_ms.mark_shutting_down();
                sig_router.mark_shutting_down();
                sig_gate.mark_shutting_down();
                let _ = sig_quit.send(true);
            }
            #[cfg(not(unix))]
            {
                if tokio::signal::ctrl_c().await.is_ok() {
                    sig_ms.mark_shutting_down();
                    sig_router.mark_shutting_down();
                    sig_gate.mark_shutting_down();
                    let _ = sig_quit.send(true);
                }
            }
        });

        Ok(Self {
            identity,
            paths,
            config_file_path,
            config: viewer_cfg,
            limits,
            io_gate,
            core,
            frames,
            reader_hub,
            milestones,
            journal,
            quit_tx,
            quit_rx,
            ipc_task,
            signal_task,
            reg_guard,
            log_guard,
        })
    }

    /// Cooperative bounded shutdown shared across CLI `quit`, GUI close, and OS signals.
    pub async fn shutdown(mut self) {
        self.milestones.mark_shutting_down();
        self.io_gate.mark_shutting_down();
        let _ = self.quit_tx.send(true);
        self.signal_task.abort();

        let _ = tokio::time::timeout(Duration::from_secs(2), self.ipc_task).await;
        self.core.shutdown().await;
        self.reg_guard.cleanup();

        tracing::info!(
            target: "viewer::startup",
            boot_id = self.milestones.boot_id(),
            elapsed_ms = self.milestones.elapsed_ms(),
            "viewer host stopped cleanly"
        );
        drop(self.log_guard.take());
    }
}

/// One-shot generalized plugin action request for CLI-less runners (headless verification).
#[derive(Debug, Clone)]
pub struct HeadlessPluginActionRequest {
    pub path: PathBuf,
    pub plugin_id: String,
    pub action_id: String,
    pub hook: Option<String>,
    pub panel_id: Option<String>,
    /// Optional normalized `0..=1` source rectangle as `[x, y, width, height]`.
    pub rect: Option<[f32; 4]>,
    pub params: std::collections::BTreeMap<String, serde_json::Value>,
}

/// Resolve the cache root used for plugin snapshots without starting a host/IPC server.
fn headless_snapshot_root(profile: Option<&str>, sandbox_dir: Option<PathBuf>) -> Option<PathBuf> {
    resolve_viewer_identity(profile, sandbox_dir, Some("default"))
        .ok()
        .map(|(_, paths)| paths.cache_dir.clone())
}

/// Decode `path` inside an isolated in-memory core and run one plugin action to completion.
///
/// Shares the exact dispatch + snapshot + plugin pipeline the GUI uses (`InvokePluginAction` →
/// `PluginHost`); only the trigger differs, so headless never forks the command path.
pub fn run_plugin_action_headless(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    limits: DecodeLimits,
    request: HeadlessPluginActionRequest,
) -> Result<serde_json::Value, String> {
    let frames = SharedFrameStore::new();
    let mut opts = viewer_core::ViewerCoreOptions {
        limits_override: Some(limits),
        plugin_snapshot_root: headless_snapshot_root(profile, sandbox_dir.clone()),
        ..Default::default()
    };
    opts.config = opts.config.sanitized();

    let path_str = request.path.to_string_lossy().into_owned();
    let region = request.rect.map(
        |[x, y, width, height]| viewer_protocol::ViewerRegionSelection {
            x,
            y,
            width,
            height,
            layout: "single".to_owned(),
            canvas_x: 0.0,
            canvas_y: 0.0,
            canvas_width: 0.0,
            canvas_height: 0.0,
        },
    );
    let action_request = viewer_protocol::ViewerPluginActionRequest {
        plugin_id: request.plugin_id.clone(),
        action_id: request.action_id.clone(),
        hook: request.hook.clone(),
        panel_id: request.panel_id.clone(),
        params: request.params.clone(),
        region,
        target_region_id: None,
        preview: false,
    }
    .sanitized();
    if action_request
        .region
        .as_ref()
        .is_some_and(|r| r.is_degenerate())
    {
        return Err("region selection is empty".to_owned());
    }

    let mut core = ViewerCore::with_options(opts, frames.clone(), None);
    let open = core.apply_sync_for_replay(Envelope::new(
        "headless-open",
        ClientKind::Cli,
        ViewerCommand::Open {
            path: path_str.clone(),
        },
    ));
    if !open.ok {
        return Err(format!(
            "cannot open {path_str}: {}",
            open.error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(|| "unknown error".to_owned())
        ));
    }
    let state = core.state().clone();
    if state.load_status != viewer_protocol::LoadStatus::Ready {
        return Err(format!(
            "image is not ready: {:?}",
            state
                .last_error
                .map(|e| format!("{}: {}", e.code, e.message))
        ));
    }

    // Discovery + run are explicit here: boot never touched the plugin registry.
    let catalog_probe = core.apply_sync_for_replay(Envelope::new(
        "headless-plugin-list",
        ClientKind::Cli,
        ViewerCommand::PluginList { refresh: false },
    ));
    if !catalog_probe.ok {
        return Err("plugin discovery failed".to_owned());
    }
    let catalog = core.plugin_host().catalog().cloned().unwrap_or_default();
    let Some(plugin) = catalog.find(&action_request.plugin_id) else {
        return Err(format!(
            "plugin '{}' was not discovered (search dirs: {})",
            action_request.plugin_id,
            if catalog.search_dirs.is_empty() {
                "<none>".to_owned()
            } else {
                catalog.search_dirs.join(", ")
            }
        ));
    };
    if !plugin.available {
        return Err(format!(
            "plugin '{}' is unavailable ({})",
            plugin.id,
            plugin.missing_capabilities.join(", ")
        ));
    }

    let hook = action_request.hook.clone().unwrap_or_else(|| {
        if action_request.region.is_some() {
            "viewer.image_region_action.v1".to_owned()
        } else {
            "viewer.image_action".to_owned()
        }
    });
    let journal_entry = viewer_protocol::plugin::PluginActionJournalEntry::from_request(
        &action_request,
        &hook,
        &state.current_path.clone().unwrap_or_default(),
        state.current_index.unwrap_or(0),
        state.content_generation,
        core.current_entry_is_virtual(),
    );
    let run = core.apply_sync_for_replay(Envelope::new(
        "headless-plugin-run",
        ClientKind::Cli,
        ViewerCommand::InvokePluginAction {
            request: action_request.clone(),
        },
    ));
    if !run.ok {
        return Err(format!(
            "plugin action rejected: {}",
            run.error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(|| "unknown error".to_owned())
        ));
    }

    let snapshot_source = if action_request.region.is_some() {
        let Some(frame) = frames.latest() else {
            return Err("image content is not ready".to_owned());
        };
        let pyramid = frame.image.pyramid.as_ref().map(|levels| {
            levels
                .iter()
                .map(|level| (level.width, level.height, level.rgba8.clone()))
                .collect::<Vec<_>>()
        });
        Some(viewer_core::plugin_host::FrameSnapshotSource::new(
            frame.image.width,
            frame.image.height,
            frame.image.rgba8.clone(),
            pyramid,
        ))
    } else {
        None
    };
    let result = core.run_plugin_action_blocking(
        &action_request,
        snapshot_source
            .as_ref()
            .map(|s| s as &dyn viewer_core::plugin_host::RegionSnapshotSource),
    )?;
    let final_state = core.state().clone();
    Ok(serde_json::json!({
        "status": "done",
        "path": path_str,
        "plugin_id": action_request.plugin_id,
        "action_id": action_request.action_id,
        "virtual_entry": journal_entry.virtual_entry,
        "checksum": journal_entry.checksum(),
        "journal": journal_entry,
        "plugin_catalog": catalog,
        "result": result,
        "active_plugin_job": final_state.active_plugin_job,
        "plugin_panels": final_state.plugin_panels,
        "revision": final_state.revision,
        "content_generation": final_state.content_generation,
    }))
}

/// One-shot Quick Edit + Export request for headless runners & automation.
#[derive(Debug, Clone)]
pub struct HeadlessExportRequest {
    pub path: PathBuf,
    pub request: viewer_protocol::ViewerExportRequest,
}

/// One-shot Quick Edit + Print request for headless runners & automation.
#[derive(Debug, Clone)]
pub struct HeadlessPrintRequest {
    pub path: PathBuf,
    pub request: viewer_protocol::ViewerPrintRequest,
}

/// Open `path` inside an isolated in-memory core and return the exported/printed report.
///
/// Dispatches the very same `ExportImage` / `PrintImage` commands the GUI and `viewerctl` use,
/// so the pixel pipeline, edit stack, PDF writer, and CUPS handoff never fork per caller.
fn run_export_or_print_headless(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    limits: DecodeLimits,
    path: &Path,
    command: ViewerCommand,
) -> Result<serde_json::Value, String> {
    let frames = SharedFrameStore::new();
    let mut opts = viewer_core::ViewerCoreOptions {
        limits_override: Some(limits),
        plugin_snapshot_root: headless_snapshot_root(profile, sandbox_dir),
        ..Default::default()
    };
    opts.config = opts.config.sanitized();

    let mut core = ViewerCore::with_options(opts, frames.clone(), None);
    let path_str = path.to_string_lossy().into_owned();
    let open = core.apply_sync_for_replay(Envelope::new(
        "headless-open",
        ClientKind::Cli,
        ViewerCommand::Open {
            path: path_str.clone(),
        },
    ));
    if !open.ok {
        return Err(format!(
            "cannot open {path_str}: {}",
            open.error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(|| "unknown error".to_owned())
        ));
    }
    let state = core.state().clone();
    if state.load_status != viewer_protocol::LoadStatus::Ready {
        return Err(format!(
            "image is not ready: {:?}",
            state
                .last_error
                .map(|e| format!("{}: {}", e.code, e.message))
        ));
    }

    let response =
        core.apply_sync_for_replay(Envelope::new("headless-export", ClientKind::Cli, command));
    let revision = response.revision;
    let data = response.data.unwrap_or_default();
    if !response.ok {
        return Err(format!(
            "export rejected: {}",
            response
                .error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(|| "unknown error".to_owned())
        ));
    }
    let final_state = core.state().clone();
    let mut report = data;
    if let serde_json::Value::Object(ref mut map) = report {
        map.insert("status".to_owned(), serde_json::json!("done"));
        map.insert("path".to_owned(), serde_json::json!(path_str));
        map.insert(
            "virtual_entry".to_owned(),
            serde_json::json!(core.current_entry_is_virtual()),
        );
        map.insert("revision".to_owned(), serde_json::json!(revision));
        map.insert(
            "content_generation".to_owned(),
            serde_json::json!(final_state.content_generation),
        );
        map.insert(
            "edit".to_owned(),
            serde_json::to_value(&final_state.edit).unwrap_or_default(),
        );
    }
    Ok(report)
}

/// Decode `path` and export it (edits + view transform baked in) without starting IPC.
pub fn run_export_headless(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    limits: DecodeLimits,
    request: HeadlessExportRequest,
) -> Result<serde_json::Value, String> {
    run_export_or_print_headless(
        profile,
        sandbox_dir,
        limits,
        &request.path,
        ViewerCommand::ExportImage {
            request: request.request,
        },
    )
}

/// Decode `path` and print it (via CUPS `lp`) without starting IPC.
pub fn run_print_headless(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    limits: DecodeLimits,
    request: HeadlessPrintRequest,
) -> Result<serde_json::Value, String> {
    run_export_or_print_headless(
        profile,
        sandbox_dir,
        limits,
        &request.path,
        ViewerCommand::PrintImage {
            request: request.request,
        },
    )
}

/// Advertised CUPS destinations (`lpstat`), for headless capability probes.
pub fn run_print_destinations_headless() -> serde_json::Value {
    serde_json::json!({
        "status": "done",
        "destinations": viewer_core::edit::discover_print_destinations(),
    })
}

/// Replay a recorded `commands.jsonl` file inside an isolated in-memory `ViewerCore`
/// without opening sockets or windows.
pub fn replay_journal_file(
    journal_path: &Path,
    limits: DecodeLimits,
    stop_on_error: bool,
) -> Result<serde_json::Value, String> {
    let records = Journal::read_records::<ViewerCommand>(journal_path, None)
        .map_err(|e| format!("cannot read journal {}: {e}", journal_path.display()))?;
    let frames = SharedFrameStore::new();
    let mut core = ViewerCore::new(limits, frames, None);
    let report = fw_automation::replay_journal_records(&records, stop_on_error, |env| {
        core.apply_sync_for_replay(env)
    });
    let final_state = core.state().clone();
    let normalized = final_state.normalized();
    Ok(serde_json::json!({
        "report": report,
        "final_state": final_state,
        "normalized_state": normalized,
    }))
}
