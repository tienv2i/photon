//! Shared host lifecycle, `(app_id, profile, instance_id)` isolation, independent per-app
//! `ManagerConfig` persistence, IPC server wiring, OS signal handling, and sandbox replay.
//!
//! Zero GUI dependencies — shared identically by `manager-headless` and `manager-gui`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
    AppBranding, AppIdentity, AppPaths, DEFAULT_MAX_RECENT_ITEMS, Journal, Profile,
    RecentItemsFile, load_json_or_recover, write_json_atomically,
};
use manager_core::{
    FavoritesPersistHook, ManagerCore, ManagerCoreOptions, RepaintHook, ThumbDiagnosticsSlot,
    WindowFocusHook,
};
use manager_protocol::{
    IoModeSetting, MANAGER_APP_ID_BASE, MANAGER_APP_SLUG, MANAGER_DISPLAY_NAME, MANAGER_ENV_PREFIX,
    ManagerCommand, ManagerConfig, ManagerEvent, ManagerQuery, ThumbDiagnostics,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub const MANAGER_LOG_PREFIX: &str = "manager.jsonl";

pub fn manager_branding() -> AppBranding {
    AppBranding::simple(
        MANAGER_APP_SLUG,
        MANAGER_APP_ID_BASE,
        MANAGER_DISPLAY_NAME,
        MANAGER_ENV_PREFIX,
    )
}

pub fn resolve_manager_identity(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    instance: Option<&str>,
) -> Result<(AppIdentity, AppPaths), String> {
    let branding = manager_branding();
    let resolved_profile = Profile::resolve(profile, sandbox_dir, &branding.env_prefix)?;
    let identity = AppIdentity::new(
        branding,
        resolved_profile,
        instance,
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
    )?;
    let paths = AppPaths::for_identity(&identity);
    Ok((identity, paths))
}

pub fn resolve_manager_config_path(paths: &AppPaths, explicit_config: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit_config {
        return p.to_path_buf();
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

pub fn load_manager_config(path: &Path) -> ManagerConfig {
    let (cfg, _) = load_json_or_recover(
        path,
        "manager_config",
        |loaded: ManagerConfig| {
            let clean = loaded.clone().sanitized();
            let changed = clean != loaded;
            (clean, changed)
        },
        ManagerConfig::default,
    );
    cfg
}

pub fn save_manager_config(cfg: &ManagerConfig, path: &Path) -> std::io::Result<()> {
    write_json_atomically(&cfg.clone().sanitized(), path)
}

pub fn resolve_thumb_cache_dir(paths: &AppPaths) -> PathBuf {
    paths.cache_dir.join("thumbs")
}

fn record_recent_for_command(recent_path: &Path, cmd: &ManagerCommand) {
    let raw_target = match cmd {
        ManagerCommand::OpenFolder { path }
        | ManagerCommand::Navigate { path }
        | ManagerCommand::RevealFile { path } => path.as_str(),
        _ => return,
    };
    if let Some(decoded) = decode_uri_or_path(raw_target) {
        let recorded = if decoded.is_file() {
            decoded.parent().unwrap_or(&decoded).to_path_buf()
        } else {
            decoded
        };
        let mut recent = RecentItemsFile::load(recent_path);
        recent.record_opened(&recorded.to_string_lossy(), DEFAULT_MAX_RECENT_ITEMS);
        let _ = recent.save(recent_path);
    }
}

fn read_activation_token_from_env() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("DESKTOP_STARTUP_ID")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

pub fn send_focus_window(rt_handle: &tokio::runtime::Handle, socket_path: &Path) -> bool {
    let activation_token = read_activation_token_from_env();
    let sock = socket_path.to_path_buf();
    let env = Envelope::new(
        "reuse-focus",
        ClientKind::Cli,
        ManagerCommand::ActivateWindow { activation_token },
    );
    let req: IpcRequest<ManagerCommand, ManagerQuery> = IpcRequest::Dispatch { envelope: env };
    let resp: Result<IpcResponse<ManagerEvent>, String> = rt_handle.block_on(send_once_timeout(
        &sock,
        &req,
        Duration::from_millis(200),
        Duration::from_millis(500),
    ));
    matches!(resp, Ok(IpcResponse::Command { .. }))
}

pub fn try_forward_open_to_default_instance(
    rt_handle: &tokio::runtime::Handle,
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    target: Option<&str>,
    reveal: bool,
) -> Result<bool, String> {
    let (_, default_paths) = resolve_manager_identity(profile, sandbox_dir, Some("default"))?;
    let sock = default_paths.socket_path;
    if !sock.exists() || !is_socket_alive(&sock) {
        return Ok(false);
    }
    if let Some(path) = target {
        let cmd = if reveal || Path::new(path).is_file() {
            ManagerCommand::RevealFile {
                path: path.to_owned(),
            }
        } else {
            ManagerCommand::OpenFolder {
                path: path.to_owned(),
            }
        };
        let env = Envelope::new("reuse-open-folder", ClientKind::Cli, cmd);
        let req: IpcRequest<ManagerCommand, ManagerQuery> = IpcRequest::Dispatch { envelope: env };
        let resp: Result<IpcResponse<ManagerEvent>, String> =
            rt_handle.block_on(send_once_timeout(
                &sock,
                &req,
                Duration::from_millis(250),
                Duration::from_millis(800),
            ));
        if !matches!(resp, Ok(IpcResponse::Command { .. })) {
            return Ok(false);
        }
    }
    let _ = send_focus_window(rt_handle, &sock);
    Ok(true)
}

#[derive(Clone)]
pub struct HostLaunchConfig {
    pub profile: Option<String>,
    pub sandbox_dir: Option<PathBuf>,
    pub instance: String,
    pub mode: String,
    pub config_path: Option<PathBuf>,
    pub initial_target: Option<String>,
    pub initial_reveal: bool,
    pub with_stderr_log: bool,
    pub io_mode_override: Option<IoModeSetting>,
    pub thumb_diag: ThumbDiagnosticsSlot,
    pub repaint_hook: Option<RepaintHook>,
    pub focus_hook: Option<WindowFocusHook>,
}

impl Default for HostLaunchConfig {
    fn default() -> Self {
        Self {
            profile: None,
            sandbox_dir: None,
            instance: "default".to_owned(),
            mode: "headless".to_owned(),
            config_path: None,
            initial_target: None,
            initial_reveal: false,
            with_stderr_log: false,
            io_mode_override: None,
            thumb_diag: Arc::new(std::sync::Mutex::new(ThumbDiagnostics::default())),
            repaint_hook: None,
            focus_hook: None,
        }
    }
}

pub struct StartedManagerHost {
    pub identity: AppIdentity,
    pub paths: AppPaths,
    pub config_file_path: PathBuf,
    pub config: ManagerConfig,
    pub core: CoreHandle<ManagerCore>,
    pub milestones: MilestoneTracker,
    pub journal: Arc<Journal>,
    pub quit_tx: watch::Sender<bool>,
    pub quit_rx: watch::Receiver<bool>,
    ipc_task: JoinHandle<std::io::Result<()>>,
    signal_task: JoinHandle<()>,
    reg_guard: InstanceRegistrationGuard,
    log_guard: Option<LoggingGuard>,
}

impl StartedManagerHost {
    pub fn start_on(
        rt_handle: &tokio::runtime::Handle,
        cfg: HostLaunchConfig,
        debug_router: DebugRouter,
    ) -> Result<Self, String> {
        let milestones = MilestoneTracker::new();
        let (identity, paths) = resolve_manager_identity(
            cfg.profile.as_deref(),
            cfg.sandbox_dir.clone(),
            Some(&cfg.instance),
        )?;
        paths
            .ensure_runtime_dirs()
            .map_err(|e| format!("failed to prepare runtime directories: {e}"))?;

        let config_file_path = resolve_manager_config_path(&paths, cfg.config_path.as_deref());
        let mut manager_cfg = load_manager_config(&config_file_path);
        if let Some(io_mode) = cfg.io_mode_override {
            manager_cfg.cache.io_mode = io_mode;
        }
        manager_cfg = manager_cfg.sanitized();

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
            MANAGER_LOG_PREFIX,
            "info,fw=debug,manager=debug",
            cfg.with_stderr_log,
        )?;

        let journal = Arc::new(
            Journal::new(
                &paths.journal_dir,
                milestones.boot_id(),
                &identity.app_id,
                &identity.instance_id,
            )
            .map_err(|e| format!("failed to open command journal: {e}"))?,
        );

        let fav_cfg_path = config_file_path.clone();
        let favorites_hook: FavoritesPersistHook = Arc::new(move |favorites| {
            let mut latest = load_manager_config(&fav_cfg_path);
            latest.manager.favorites = favorites.to_vec();
            let _ = save_manager_config(&latest, &fav_cfg_path);
        });

        let manager_core = ManagerCore::with_options(ManagerCoreOptions {
            config: manager_cfg.clone(),
            thumb_diag: cfg.thumb_diag,
            repaint_hook: cfg.repaint_hook,
            focus_hook: cfg.focus_hook,
            favorites_hook: Some(favorites_hook),
        });
        let core = CoreRuntime::spawn_on(rt_handle, manager_core, RuntimeOptions::default());
        let _core_ms = milestones.mark_core_ready();

        let initial_dir = cfg.initial_target.clone().or_else(|| {
            match manager_cfg.manager.startup_folder_mode {
                manager_protocol::StartupFolderMode::LastFolder => {
                    if let Some(last) = &manager_cfg.manager.last_folder
                        && Path::new(last).is_dir()
                    {
                        return Some(last.clone());
                    }
                }
                manager_protocol::StartupFolderMode::CustomFolder => {
                    if let Some(custom) = &manager_cfg.manager.custom_startup_folder
                        && Path::new(custom).is_dir()
                    {
                        return Some(custom.clone());
                    }
                }
                manager_protocol::StartupFolderMode::DefaultPictures => {}
            }
            std::env::var("HOME").ok().map(|h| {
                let pic = PathBuf::from(&h).join("Pictures");
                if pic.is_dir() {
                    pic.to_string_lossy().into_owned()
                } else {
                    h
                }
            })
        });

        if let Some(target) = initial_dir {
            let cmd = if cfg.initial_reveal || Path::new(&target).is_file() {
                ManagerCommand::RevealFile { path: target }
            } else {
                ManagerCommand::OpenFolder { path: target }
            };
            let env = Envelope::new("boot-open-folder", ClientKind::Cli, cmd);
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
        }
        milestones.mark_content_ready();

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
                content_generation: snap.listing_epoch,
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
        let on_dispatch_done: DispatchHook<ManagerCommand> = Arc::new(move |env, resp| {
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
                Journal::read_records::<ManagerCommand>(path, None).map_err(|e| e.to_string())?;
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
        tracing::info!(target: "manager::perf", elapsed_ms = control_ms, "control_ready");

        let sig_quit = quit_tx.clone();
        let sig_ms = milestones.clone();
        let sig_router = debug_router;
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
                let _ = sig_quit.send(true);
            }
            #[cfg(not(unix))]
            {
                if tokio::signal::ctrl_c().await.is_ok() {
                    sig_ms.mark_shutting_down();
                    sig_router.mark_shutting_down();
                    let _ = sig_quit.send(true);
                }
            }
        });

        Ok(Self {
            identity,
            paths,
            config_file_path,
            config: manager_cfg,
            core,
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

    pub async fn shutdown(mut self) {
        self.milestones.mark_shutting_down();
        let _ = self.quit_tx.send(true);
        self.signal_task.abort();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.ipc_task).await;
        self.core.shutdown().await;
        self.reg_guard.cleanup();
        drop(self.log_guard.take());
    }
}

pub fn replay_journal_file(
    journal_path: &Path,
    stop_on_error: bool,
) -> Result<serde_json::Value, String> {
    let records = Journal::read_records::<ManagerCommand>(journal_path, None)
        .map_err(|e| format!("cannot read journal {}: {e}", journal_path.display()))?;
    let mut core = ManagerCore::new(ManagerConfig::default());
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
