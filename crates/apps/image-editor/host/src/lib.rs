//! Shared host lifecycle, `(app_id, profile, instance_id)` isolation, independent per-app
//! `EditorConfig` persistence, IPC server wiring, OS signal handling, and sandbox replay.
//!
//! Zero GUI dependencies — shared identically by `editor-headless` and `editor-gui`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use comp_open::decode_uri_or_path;
use editor_core::{
    DiagnosticsSlot, EditorCore, EditorCoreOptions, RepaintHook, SharedClipboardSlot,
    SharedDocumentStore, WindowFocusHook, new_shared_clipboard_slot, new_shared_document_store,
};
use editor_protocol::{
    EDITOR_APP_ID_BASE, EDITOR_APP_SLUG, EDITOR_DISPLAY_NAME, EDITOR_ENV_PREFIX, EditorCommand,
    EditorConfig, EditorDiagnostics, EditorEvent, EditorQuery,
};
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
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub const EDITOR_LOG_PREFIX: &str = "editor.jsonl";

pub fn editor_branding() -> AppBranding {
    AppBranding::simple(
        EDITOR_APP_SLUG,
        EDITOR_APP_ID_BASE,
        EDITOR_DISPLAY_NAME,
        EDITOR_ENV_PREFIX,
    )
}

pub fn resolve_editor_identity(
    profile: Option<&str>,
    sandbox_dir: Option<PathBuf>,
    instance: Option<&str>,
) -> Result<(AppIdentity, AppPaths), String> {
    let branding = editor_branding();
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

pub fn resolve_editor_config_path(paths: &AppPaths, explicit_config: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit_config {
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

pub fn load_editor_config(path: &Path) -> EditorConfig {
    let (cfg, _) = load_json_or_recover(
        path,
        "editor_config",
        |loaded: EditorConfig| {
            let clean = loaded.clone().sanitized();
            let changed = clean != loaded;
            (clean, changed)
        },
        EditorConfig::default,
    );
    cfg
}

pub fn save_editor_config(cfg: &EditorConfig, path: &Path) -> std::io::Result<()> {
    write_json_atomically(&cfg.clone().sanitized(), path)
}

fn record_recent_for_command(recent_path: &Path, cmd: &EditorCommand) {
    let raw_target = match cmd {
        EditorCommand::OpenFile { path } | EditorCommand::ImportLayer { path } => path.as_str(),
        EditorCommand::SaveDocument { path: Some(path) } => path.as_str(),
        _ => return,
    };
    if let Some(decoded) = decode_uri_or_path(raw_target) {
        let mut recent = RecentItemsFile::load(recent_path);
        recent.record_opened(&decoded.to_string_lossy(), DEFAULT_MAX_RECENT_ITEMS);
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
        EditorCommand::ActivateWindow { activation_token },
    );
    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Dispatch { envelope: env };
    let resp: Result<IpcResponse<EditorEvent>, String> = rt_handle.block_on(send_once_timeout(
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
) -> Result<bool, String> {
    let (_, default_paths) = resolve_editor_identity(profile, sandbox_dir, Some("default"))?;
    let sock = default_paths.socket_path;
    if !sock.exists() || !is_socket_alive(&sock) {
        return Ok(false);
    }
    if let Some(path) = target {
        let env = Envelope::new(
            "reuse-open-file",
            ClientKind::Cli,
            EditorCommand::OpenFile {
                path: path.to_owned(),
            },
        );
        let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Dispatch { envelope: env };
        let resp: Result<IpcResponse<EditorEvent>, String> = rt_handle.block_on(send_once_timeout(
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
    pub create_default_doc: bool,
    pub with_stderr_log: bool,
    pub doc_store: SharedDocumentStore,
    pub clipboard_slot: SharedClipboardSlot,
    pub diagnostics: DiagnosticsSlot,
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
            create_default_doc: true,
            with_stderr_log: false,
            doc_store: new_shared_document_store(),
            clipboard_slot: new_shared_clipboard_slot(),
            diagnostics: Arc::new(std::sync::Mutex::new(EditorDiagnostics::default())),
            repaint_hook: None,
            focus_hook: None,
        }
    }
}

pub struct StartedEditorHost {
    pub identity: AppIdentity,
    pub paths: AppPaths,
    pub config_file_path: PathBuf,
    pub config: EditorConfig,
    pub doc_store: SharedDocumentStore,
    pub clipboard_slot: SharedClipboardSlot,
    pub core: CoreHandle<EditorCore>,
    pub milestones: MilestoneTracker,
    pub journal: Arc<Journal>,
    pub quit_tx: watch::Sender<bool>,
    pub quit_rx: watch::Receiver<bool>,
    ipc_task: JoinHandle<std::io::Result<()>>,
    signal_task: JoinHandle<()>,
    reg_guard: InstanceRegistrationGuard,
    log_guard: Option<LoggingGuard>,
}

impl StartedEditorHost {
    pub fn start_on(
        rt_handle: &tokio::runtime::Handle,
        cfg: HostLaunchConfig,
        debug_router: DebugRouter,
    ) -> Result<Self, String> {
        let milestones = MilestoneTracker::new();
        let (identity, paths) = resolve_editor_identity(
            cfg.profile.as_deref(),
            cfg.sandbox_dir.clone(),
            Some(&cfg.instance),
        )?;
        paths
            .ensure_runtime_dirs()
            .map_err(|e| format!("failed to prepare runtime directories: {e}"))?;

        let config_file_path = resolve_editor_config_path(&paths, cfg.config_path.as_deref());
        let editor_cfg = load_editor_config(&config_file_path).sanitized();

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
            EDITOR_LOG_PREFIX,
            "info,fw=debug,editor=debug",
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

        let doc_store = cfg.doc_store.clone();
        let clipboard_slot = cfg.clipboard_slot.clone();
        let editor_core = EditorCore::with_options(EditorCoreOptions {
            config: editor_cfg.clone(),
            doc_store: doc_store.clone(),
            clipboard_slot: clipboard_slot.clone(),
            diagnostics: cfg.diagnostics,
            repaint_hook: cfg.repaint_hook,
            focus_hook: cfg.focus_hook,
        });
        let core = CoreRuntime::spawn_on(rt_handle, editor_core, RuntimeOptions::default());
        let _core_ms = milestones.mark_core_ready();

        if let Some(target) = cfg.initial_target.clone() {
            let env = Envelope::new(
                "boot-open-file",
                ClientKind::Cli,
                EditorCommand::OpenFile { path: target },
            );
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
        } else if cfg.create_default_doc {
            let env = Envelope::new(
                "boot-new-doc",
                ClientKind::Cli,
                EditorCommand::NewDocument {
                    title: None,
                    width: editor_cfg.workspace.default_doc_width,
                    height: editor_cfg.workspace.default_doc_height,
                },
            );
            let core_boot = core.clone();
            let journal_boot = journal.clone();
            rt_handle.block_on(async move {
                if let Ok(resp) = core_boot.dispatch(env.clone()).await {
                    let _ = journal_boot.record_dispatch(&env, &resp);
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
            let content_generation = snap.active_document().map(|d| d.doc_revision).unwrap_or(0);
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
                content_generation,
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
        let on_dispatch_done: DispatchHook<EditorCommand> = Arc::new(move |env, resp| {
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
                Journal::read_records::<EditorCommand>(path, None).map_err(|e| e.to_string())?;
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
        tracing::info!(target: "editor::perf", elapsed_ms = control_ms, "control_ready");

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
            config: editor_cfg,
            doc_store,
            clipboard_slot,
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
    let records = Journal::read_records::<EditorCommand>(journal_path, None)
        .map_err(|e| format!("cannot read journal {}: {e}", journal_path.display()))?;
    let mut core = EditorCore::new(EditorConfig::default());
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

#[cfg(test)]
mod tests {
    use super::*;
    use editor_protocol::BlendMode;

    #[test]
    fn journal_replay_multi_step_session_is_deterministic_with_zero_divergences() {
        let dir =
            std::env::temp_dir().join(format!("photon-editor-host-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ora_path = dir.join("saved.ora");
        let export_path = dir.join("exported.png");

        let journal = Journal::new(&dir, "boot-replay-test", "editor-test", "inst-1").unwrap();
        let mut live_core = EditorCore::new(EditorConfig::default());

        fn dispatch_and_record(
            live_core: &mut EditorCore,
            journal: &Journal,
            id: &str,
            cmd: EditorCommand,
        ) {
            let env = Envelope::new(id.to_owned(), ClientKind::Cli, cmd);
            let resp = live_core.apply_sync_for_replay(env.clone());
            assert!(resp.ok, "live command {id} failed: {:?}", resp.error);
            journal.record_dispatch(&env, &resp).unwrap();
        }

        dispatch_and_record(
            &mut live_core,
            &journal,
            "1",
            EditorCommand::NewDocument {
                title: Some("ReplayDoc".to_owned()),
                width: 64,
                height: 64,
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "2",
            EditorCommand::AddEmptyLayer {
                name: Some("Painted".to_owned()),
            },
        );
        let top_id = live_core
            .state()
            .active_document()
            .unwrap()
            .active_layer_id
            .unwrap();
        dispatch_and_record(
            &mut live_core,
            &journal,
            "3",
            EditorCommand::MoveLayer {
                layer_id: top_id,
                offset_x: 12,
                offset_y: 8,
                gesture_id: None,
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "4",
            EditorCommand::SetLayerOpacity {
                layer_id: top_id,
                opacity: 0.75,
                gesture_id: None,
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "5",
            EditorCommand::SetLayerBlendMode {
                layer_id: top_id,
                blend_mode: BlendMode::Multiply,
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "6",
            EditorCommand::AddLayerMask { layer_id: top_id },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "7",
            EditorCommand::SetLayerClipped {
                layer_id: top_id,
                clipped: true,
            },
        );
        dispatch_and_record(&mut live_core, &journal, "8", EditorCommand::Undo);
        dispatch_and_record(&mut live_core, &journal, "9", EditorCommand::Redo);
        dispatch_and_record(
            &mut live_core,
            &journal,
            "10",
            EditorCommand::SaveDocument {
                path: Some(ora_path.to_string_lossy().into_owned()),
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "11",
            EditorCommand::OpenFile {
                path: ora_path.to_string_lossy().into_owned(),
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "12",
            EditorCommand::ImportLayer {
                path: ora_path.to_string_lossy().into_owned(),
            },
        );
        dispatch_and_record(
            &mut live_core,
            &journal,
            "13",
            EditorCommand::ExportDocument {
                path: export_path.to_string_lossy().into_owned(),
                confirm_flatten: true,
                quality: Some(90),
            },
        );

        let expected_norm = live_core.state().normalized();
        let jpath = journal.path().unwrap().to_path_buf();
        let replay = replay_journal_file(&jpath, true).expect("replay should succeed");

        assert_eq!(replay["report"]["divergences"].as_u64(), Some(0));
        assert_eq!(replay["report"]["total_records"].as_u64(), Some(13));
        assert_eq!(replay["report"]["replayed"].as_u64(), Some(13));
        assert_eq!(
            replay["normalized_state"],
            serde_json::to_value(&expected_norm).unwrap()
        );
        assert!(ora_path.is_file());
        assert!(export_path.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
