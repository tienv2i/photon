//! Standalone GUI host (`photon-image-manager`) built directly on `eframe` 0.37 (`Glow`),
//! `comp-egui-kit`, `comp-egui-viewport`, `comp-dir-scan`, `comp-image`, `comp-open`,
//! and `manager-core` / `manager-host`.

mod components;
mod thumbnail_coordinator;
mod ui_prefs;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use comp_dir_scan::browser::{ThumbSize, list_subdirectories, step_thumb_size};
use comp_egui_kit::{
    ActiveFontInfo, ButtonVariant, ClipboardService, CompanionAppLaunchSpec, CompanionLaunchMode,
    DesignTokens, DialogAction, DialogFooterButton, DialogFooterSpec, DpiController,
    FileFilterSpec, FontManager, FontSourcePolicy, Icon, OwnedPopupMenuEntry, OwnedPopupMenuItem,
    PendingActivationTokenSlot, PendingDialog, PluginContextMenuEntryView,
    PluginContextMenuPlacement, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, ScaleState,
    ThemeController, WindowFocusHelper, active_palette, build_plugin_context_menu_sections,
    confirm_dialog, copy_file_to_dir, launch_companion_app_with_activation,
    modal_dialog_with_footer, open_externally_system, owned_popup_menu_with_options,
    paint_drop_overlay, poll_file_drop, popup_menu, render_modal_lock_scrim_with_rect,
};
use comp_egui_viewport::{
    SemanticCollector, ThumbnailTexturePool, ViewportSemanticNode, WindowCommandController,
    WindowCommandOutcome, WindowCommandSpec, WindowControlKind, WindowResizeSpec, WindowResizeUnit,
    request_viewport_screenshot,
};
use comp_image::{DecodeLimits, ThumbnailDiskCache, decode_rgba8_with_options, encode_png_rgba8};
use comp_open::decode_uri_or_path;
use components::batch_dialogs::{BatchDialogState, EligibilityStats, render_batch_dialog};
use eframe::egui;
use egui::{CornerRadius, Key, Margin, PointerButton, Pos2, Stroke, TextEdit};
use fw_observe::{
    DebugRouter, GuiActionRequest, GuiDebugCommand, GuiDebugReceiver, MilestoneTracker, RectBounds,
    ResizeUnit, ScreenshotArtifact, ScreenshotRequest, SemanticNode, UiTreeReport,
    WindowControlAction, WindowGeometryReport,
};
use fw_protocol::{
    ClientKind, ERR_BARRIER_UNMET, ERR_INVALID_REQUEST, ERR_TARGET_UNAVAILABLE, Envelope,
    ProtocolError,
};
use fw_runtime::CoreHandle;
use fw_storage::{AppPaths, now_ms, write_bytes_atomically};
use manager_core::{ThumbDiagnosticsSlot, WindowFocusHook};
use manager_host::{
    HostLaunchConfig, StartedManagerHost, load_manager_config, resolve_manager_config_path,
    resolve_manager_identity, resolve_thumb_cache_dir, save_manager_config,
    try_forward_open_to_default_instance,
};
use manager_protocol::{
    IoModeSetting, ManagerCommand, ManagerConfig, ManagerEntry, ManagerState, ManagerThumbSize,
    StartupFolderMode, ThumbDiagnostics,
};
use thumbnail_coordinator::{DemandedThumb, ManagerThumbnailCoordinator};
use tokio::sync::{oneshot, watch};
use ui_prefs::{ManagerUiPrefs, load_manager_ui_state, save_manager_ui_state};

use components::{
    ManagerMenuKind, ManagerUiIntent,
    nav_and_filter_bar::render_nav_and_filter_bar,
    plugin_action_dialog::{
        PluginActionDialogState, eligible_raster_paths, render_plugin_action_dialog,
    },
    settings_dialog::{
        ManagerCompanionRole, apply_picked_companion_command_to_draft,
        apply_picked_custom_font_to_draft, apply_picked_plugin_install,
        apply_picked_startup_folder_to_draft, render_manager_settings_dialog,
    },
    sidebars::{render_left_sidebar, render_right_sidebar},
    status_bar::render_status_bar,
    top_bar::{PluginActionsMenuEntry, render_top_bar},
    views::{filter_entries, render_manager_stage, to_scan_thumb_size},
};

const MAX_SCREENSHOT_ARTIFACT_BYTES: usize = 32 * 1024 * 1024;

enum PendingWindowReply {
    Geometry {
        request_id: String,
        reply: oneshot::Sender<Result<WindowGeometryReport, ProtocolError>>,
    },
    Action {
        reply: oneshot::Sender<Result<bool, ProtocolError>>,
    },
}

fn parse_resize_spec(
    raw: &str,
    unit: WindowResizeUnit,
    min_inner_size_pt: [f32; 2],
    timeout_ms: u64,
) -> Option<WindowCommandSpec> {
    let mut parts = raw.split(',');
    let w = parts.next()?.trim().parse::<u32>().ok()?;
    let h = parts.next()?.trim().parse::<u32>().ok()?;
    Some(WindowCommandSpec::Resize(WindowResizeSpec {
        width: w,
        height: h,
        unit,
        unmaximize: true,
        allow_below_min: false,
        min_inner_size_pt,
        timeout: Duration::from_millis(timeout_ms.clamp(50, 30_000)),
    }))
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

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-manager",
    version,
    about = "Standalone Photon Manager GUI built on Photon Framework"
)]
struct Cli {
    #[arg(long)]
    profile: Option<String>,

    #[arg(long)]
    sandbox_dir: Option<PathBuf>,

    #[arg(long)]
    instance: Option<String>,

    #[arg(long)]
    config: Option<PathBuf>,

    #[arg(long, value_enum)]
    io_mode: Option<CliIoMode>,

    #[arg(long)]
    new_window: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Reveal and select a specific file in its parent folder.
    #[arg(long)]
    reveal: Option<PathBuf>,

    /// Optional initial folder or image file to open.
    target: Option<String>,
}

struct PendingScreenshot {
    request: ScreenshotRequest,
    enqueued_at: Instant,
    deadline: Instant,
    reply: oneshot::Sender<Result<ScreenshotArtifact, ProtocolError>>,
}

struct ManagerEguiApp {
    rt_handle: tokio::runtime::Handle,
    core: CoreHandle<manager_core::ManagerCore>,
    state_rx: watch::Receiver<Arc<ManagerState>>,
    quit_rx: watch::Receiver<bool>,
    quit_tx: watch::Sender<bool>,
    debug_rx: GuiDebugReceiver,
    milestones: MilestoneTracker,
    paths: AppPaths,
    config_file_path: PathBuf,
    ui_state_file_path: PathBuf,
    config: ManagerConfig,
    prefs: ManagerUiPrefs,
    dpi_ctl: DpiController,
    font_mgr: FontManager,
    active_font: ActiveFontInfo,
    theme_ctl: ThemeController,
    thumb_coord: ManagerThumbnailCoordinator,
    thumb_pool: ThumbnailTexturePool,
    thumb_diag_slot: ThumbDiagnosticsSlot,
    open_folder_dialog: PendingDialog<Option<PathBuf>>,
    open_with_dialog: PendingDialog<Result<(), String>>,
    copy_to_dialog: PendingDialog<Option<PathBuf>>,
    move_to_dialog: PendingDialog<Option<PathBuf>>,
    custom_startup_folder_dialog: PendingDialog<Option<PathBuf>>,
    companion_app_dialog: PendingDialog<Option<PathBuf>>,
    custom_font_dialog: PendingDialog<Option<PathBuf>>,
    install_plugin_dialog: PendingDialog<Option<PathBuf>>,
    pending_companion_role: Option<ManagerCompanionRole>,
    pending_copy_paths: Option<Vec<String>>,
    pending_move_paths: Option<Vec<String>>,
    clipboard: ClipboardService,
    copied_files_clipboard: Vec<PathBuf>,
    expanded_folders: BTreeSet<String>,
    folder_children: HashMap<String, Vec<(String, String)>>,
    last_listing_epoch: u64,
    last_reveal_seq: u64,
    pending_reveal_path: Option<String>,
    last_root_folder: Option<String>,
    last_show_hidden: bool,
    last_window_width: u16,
    last_window_height: u16,
    last_window_maximized: bool,
    path_editing: bool,
    folder_input: String,
    request_path_focus: bool,
    filter_bar_open: bool,
    filter_query: String,
    filter_case_sensitive: bool,
    filter_regex: bool,
    request_filter_focus: bool,
    quick_access_editing: bool,
    selection_anchor: Option<String>,
    toolbar_overflow_open: bool,
    active_menu: Option<ManagerMenuKind>,
    last_sort_anchor: Option<(Pos2, egui::Rect)>,
    entry_context_menu: Option<(String, Pos2)>,
    quick_context_menu: Option<(String, Pos2)>,
    rename_modal_open: bool,
    rename_target_path: String,
    rename_input: String,
    rename_focus_next: bool,
    new_folder_modal_open: bool,
    new_folder_input: String,
    new_folder_focus_next: bool,
    delete_confirm_open: bool,
    delete_confirm_paths: Vec<String>,
    batch_dialog: BatchDialogState,
    plugin_action_dialog: PluginActionDialogState,
    batch_output_folder_dialog: PendingDialog<Option<PathBuf>>,
    last_seen_batch_job_id: u64,
    shortcuts_modal_open: bool,
    status_notice: Option<String>,
    last_nodes: Vec<ViewportSemanticNode>,
    injected_events: Vec<egui::Event>,
    pending_screenshots: VecDeque<PendingScreenshot>,
    pending_ui_trees: Vec<oneshot::Sender<Result<UiTreeReport, ProtocolError>>>,
    pending_actions: Vec<(
        GuiActionRequest,
        oneshot::Sender<Result<bool, ProtocolError>>,
    )>,
    window_ctl: WindowCommandController,
    pending_window_cmd: Option<PendingWindowReply>,
    frame_id: u64,
    first_frame_logged: bool,
    is_fullscreen: bool,
    last_ppp: f32,
    focus_seq: Arc<AtomicU64>,
    handled_focus_seq: u64,
    pending_activation_token: PendingActivationTokenSlot,
    focus_helper: WindowFocusHelper,
    plugin_bridge: fw_shell::plugin::AppPluginBridge,
    close_sent: bool,
}

impl ManagerEguiApp {
    fn current_scale_state(&mut self, ctx: &egui::Context) -> ScaleState {
        let scale = self
            .dpi_ctl
            .sync(ctx, self.prefs.ui_scale_pct, self.prefs.font_scale_pct)
            .clone();
        self.last_ppp = scale.effective_pixels_per_point;
        scale
    }

    fn dispatch_cmd(&self, cmd: ManagerCommand) {
        let core = self.core.clone();
        let env = Envelope::new(format!("gui-{}", now_ms()), ClientKind::Gui, cmd);
        self.rt_handle.spawn(async move {
            let _ = core.dispatch(env).await;
        });
    }

    fn save_config_preserving_favorites(&mut self) {
        self.prefs.sync_to_config(&mut self.config);
        // `ManagerCore` persists live Quick Access changes via `favorites_hook`. Keep GUI config
        // synchronized with `state_rx.favorites` so saving settings/folder state never clobbers
        // newly pinned, reordered, or removed Quick Access folders with the startup snapshot.
        let live_favs = self.state_rx.borrow().favorites.clone();
        self.config.manager.favorites = live_favs;
        let _ = save_manager_config(&self.config, &self.config_file_path);
    }

    fn apply_config_if_dirty(&mut self, ctx: &egui::Context) {
        self.save_config_preserving_favorites();
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::Vec2::new(
            f32::from(self.config.manager.min_width_pt.max(480)),
            f32::from(self.config.manager.min_height_pt.max(360)),
        )));
        let policy = self.prefs.font_policy();
        let prev_family = self.active_font.egui_family.clone();
        self.active_font = self
            .font_mgr
            .sync_policy(ctx, self.dpi_ctl.probe().desktop, &policy);
        self.thumb_coord.update_budgets(
            (self.config.cache.thumb_ram_budget_mib as usize) * 1024 * 1024,
            usize::from(self.config.cache.worker_threads),
        );
        self.thumb_pool
            .set_budget_bytes((self.config.cache.thumb_gpu_budget_mib as usize) * 1024 * 1024);
        if prev_family != self.active_font.egui_family {
            ctx.request_repaint();
        }
    }

    fn sync_explorer_tree(&mut self, state: &ManagerState, reset_expanded: bool) {
        if reset_expanded {
            self.expanded_folders.clear();
            self.folder_children.clear();
        }
        if self.prefs.explorer_show_root {
            #[cfg(unix)]
            {
                self.expanded_folders.insert("/".to_owned());
                self.load_subfolders_for("/", state.show_hidden);
            }
            if let Some(cur) = &state.current_folder {
                let mut chain: Vec<PathBuf> =
                    Path::new(cur).ancestors().map(Path::to_path_buf).collect();
                chain.reverse();
                for p in chain {
                    let s = p.to_string_lossy().into_owned();
                    self.expanded_folders.insert(s.clone());
                    self.load_subfolders_for(&s, state.show_hidden);
                }
            }
        } else if let Some(root) = &state.root_folder {
            self.expanded_folders.insert(root.clone());
            self.load_subfolders_for(root, state.show_hidden);
            if let Some(cur) = &state.current_folder {
                let root_p = Path::new(root);
                let mut chain: Vec<PathBuf> = Path::new(cur)
                    .ancestors()
                    .take_while(|p| p.starts_with(root_p))
                    .map(Path::to_path_buf)
                    .collect();
                chain.reverse();
                for p in chain {
                    let s = p.to_string_lossy().into_owned();
                    self.expanded_folders.insert(s.clone());
                    self.load_subfolders_for(&s, state.show_hidden);
                }
            }
        }
    }

    fn refresh_folder_children_if_needed(&mut self, state: &ManagerState) {
        if state.root_folder != self.last_root_folder {
            self.last_root_folder = state.root_folder.clone();
            self.sync_explorer_tree(state, !self.prefs.explorer_show_root);
        }
        if state.show_hidden != self.last_show_hidden {
            self.last_show_hidden = state.show_hidden;
            let keys: Vec<String> = self.expanded_folders.iter().take(64).cloned().collect();
            for k in keys {
                self.load_subfolders_for(&k, state.show_hidden);
            }
        }
        if state.listing_epoch != self.last_listing_epoch {
            self.last_listing_epoch = state.listing_epoch;
            self.thumb_coord.invalidate_epoch(state.listing_epoch);
            if let Some(cur) = &state.current_folder {
                if self.config.manager.startup_folder_mode == StartupFolderMode::LastFolder
                    && self.config.manager.last_folder.as_deref() != Some(cur.as_str())
                {
                    self.config.manager.last_folder = Some(cur.clone());
                    self.save_config_preserving_favorites();
                }
                self.sync_explorer_tree(state, false);
            }
        }
        if state.reveal_seq != self.last_reveal_seq {
            self.last_reveal_seq = state.reveal_seq;
            if let Some(sel) = state.selection.first() {
                self.pending_reveal_path = Some(sel.clone());
                self.selection_anchor = Some(sel.clone());
            }
        }
    }

    fn load_subfolders_for(&mut self, dir: &str, show_hidden: bool) {
        let children = list_subdirectories(Path::new(dir), show_hidden)
            .unwrap_or_default()
            .into_iter()
            .map(|(n, p)| (n, p.to_string_lossy().into_owned()))
            .collect();
        self.folder_children.insert(dir.to_owned(), children);
    }

    fn poll_native_dialogs(&mut self, ui: &egui::Ui, ctx: &egui::Context, state: &ManagerState) {
        if let Some(Some(folder)) = self.batch_output_folder_dialog.poll() {
            self.batch_dialog.output_folder = folder.to_string_lossy().into_owned();
        }
        if let Some(ref active) = state.active_batch
            && active.running
        {
            self.status_notice = Some(format!(
                "{}: {}/{} ({} ok, {} skipped, {} failed)…",
                active.action.label(),
                active.processed,
                active.eligible,
                active.succeeded,
                active.skipped,
                active.failed
            ));
        }
        if let Some(ref summary) = state.last_batch_summary
            && summary.job_id > self.last_seen_batch_job_id
        {
            self.last_seen_batch_job_id = summary.job_id;
            for p in &summary.modified_paths {
                self.thumb_pool.invalidate_path(Path::new(p));
                self.thumb_coord.invalidate_path(Path::new(p));
            }
            self.status_notice = Some(format!(
                "{}: {} succeeded, {} skipped, {} failed",
                summary.action.label(),
                summary.succeeded,
                summary.skipped,
                summary.failed
            ));
        }
        if let Some(Some(folder)) = self.open_folder_dialog.poll() {
            self.dispatch_cmd(ManagerCommand::OpenFolder {
                path: folder.to_string_lossy().into_owned(),
            });
        }
        if let Some(res) = self.open_with_dialog.poll()
            && let Err(e) = res
        {
            self.status_notice = Some(format!("Open With failed: {e}"));
        }
        if let Some(dest_opt) = self.copy_to_dialog.poll() {
            let paths = self.pending_copy_paths.take().unwrap_or_default();
            if let Some(dest) = dest_opt
                && !paths.is_empty()
            {
                self.dispatch_cmd(ManagerCommand::CopyTo {
                    paths,
                    destination: dest.to_string_lossy().into_owned(),
                });
                self.status_notice = Some(format!("Copied to {}", dest.display()));
            }
        }
        if let Some(dest_opt) = self.move_to_dialog.poll() {
            let paths = self.pending_move_paths.take().unwrap_or_default();
            if let Some(dest) = dest_opt
                && !paths.is_empty()
            {
                self.dispatch_cmd(ManagerCommand::MoveTo {
                    paths,
                    destination: dest.to_string_lossy().into_owned(),
                });
                self.status_notice = Some(format!("Moved to {}", dest.display()));
            }
        }
        if let Some(Some(folder)) = self.custom_startup_folder_dialog.poll() {
            let folder_str = folder.to_string_lossy().into_owned();
            if self.prefs.show_settings_dialog {
                apply_picked_startup_folder_to_draft(ctx, folder_str);
            } else {
                self.config.manager.custom_startup_folder = Some(folder_str);
                self.config.manager.startup_folder_mode = StartupFolderMode::CustomFolder;
                self.apply_config_if_dirty(ctx);
            }
        }
        if let Some(cmd_opt) = self.companion_app_dialog.poll()
            && let (Some(role), Some(cmd_path)) = (self.pending_companion_role.take(), cmd_opt)
        {
            apply_picked_companion_command_to_draft(
                ctx,
                role,
                cmd_path.to_string_lossy().into_owned(),
            );
        } else if !self.companion_app_dialog.is_open() {
            self.pending_companion_role = None;
        }
        if let Some(Some(font_path)) = self.custom_font_dialog.poll() {
            apply_picked_custom_font_to_draft(ctx, font_path.to_string_lossy().into_owned());
        }
        if let Some(Some(plugin_dir)) = self.install_plugin_dialog.poll() {
            let _ = apply_picked_plugin_install(ctx, &plugin_dir);
        }

        // Poll OS file/folder drops cleanly via comp-egui-kit::drop_target
        let drop_poll = poll_file_drop(ctx);
        if drop_poll.hovering_count > 0 {
            paint_drop_overlay(
                ui,
                ctx.content_rect(),
                "Drop folder or image to open in Manager",
            );
        }
        if let Some(first) = drop_poll.dropped_paths.into_iter().next() {
            self.dispatch_cmd(ManagerCommand::OpenFolder {
                path: first.to_string_lossy().into_owned(),
            });
        }

        let _ = state;
    }

    fn handle_shortcuts(
        &mut self,
        ctx: &egui::Context,
        state: &ManagerState,
        filtered: &[&ManagerEntry],
        intents: &mut Vec<ManagerUiIntent>,
    ) {
        if ctx.egui_wants_keyboard_input()
            || self.prefs.show_settings_dialog
            || self.rename_modal_open
            || self.new_folder_modal_open
            || self.delete_confirm_open
            || self.shortcuts_modal_open
        {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.path_editing = false;
                self.rename_modal_open = false;
                self.new_folder_modal_open = false;
                self.delete_confirm_open = false;
                self.shortcuts_modal_open = false;
            }
            return;
        }

        ctx.input(|i| {
            let cmd = i.modifiers.command;
            let shift = i.modifiers.shift;
            let alt = i.modifiers.alt;

            if cmd && i.key_pressed(Key::O) {
                intents.push(ManagerUiIntent::OpenFolderDialogRequested);
            } else if cmd && i.key_pressed(Key::F) {
                intents.push(ManagerUiIntent::ToggleFilterBar);
            } else if cmd && i.key_pressed(Key::G) && !state.selection.is_empty() {
                intents.push(ManagerUiIntent::LocateSelectedRequested);
            } else if cmd && i.key_pressed(Key::L) {
                intents.push(ManagerUiIntent::TogglePathEdit(true));
            } else if cmd && i.key_pressed(Key::H) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetShowHidden {
                    show: !state.show_hidden,
                }));
            } else if cmd && shift && i.key_pressed(Key::N) {
                intents.push(ManagerUiIntent::StartNewFolderRequested);
            } else if cmd && i.key_pressed(Key::A) {
                let all: Vec<String> = filtered.iter().map(|e| e.path.clone()).collect();
                intents.push(ManagerUiIntent::Domain(ManagerCommand::Select {
                    paths: all,
                }));
            } else if cmd && i.key_pressed(Key::C) && !state.selection.is_empty() {
                intents.push(ManagerUiIntent::CopyFilesRequested(state.selection.clone()));
            } else if cmd && i.key_pressed(Key::V) {
                intents.push(ManagerUiIntent::PasteFilesRequested);
            } else if cmd && i.key_pressed(Key::Q) {
                intents.push(ManagerUiIntent::QuitRequested);
            } else if cmd && i.key_pressed(Key::Comma) {
                intents.push(ManagerUiIntent::OpenSettings);
            } else if i.key_pressed(Key::F5) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::Refresh));
            } else if i.key_pressed(Key::F11) {
                intents.push(ManagerUiIntent::ToggleFullscreen);
            } else if i.key_pressed(Key::Questionmark) || i.key_pressed(Key::F1) {
                intents.push(ManagerUiIntent::OpenShortcuts);
            } else if (alt && i.key_pressed(Key::ArrowUp)) || i.key_pressed(Key::Backspace) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::NavigateUp));
            } else if i.key_pressed(Key::F2) && state.selection.len() == 1 {
                intents.push(ManagerUiIntent::StartRenameRequested(
                    state.selection[0].clone(),
                ));
            } else if shift && i.key_pressed(Key::Delete) && !state.selection.is_empty() {
                intents.push(ManagerUiIntent::DeletePermanentlyPrompt(
                    state.selection.clone(),
                ));
            } else if i.key_pressed(Key::Delete) && !state.selection.is_empty() {
                intents.push(ManagerUiIntent::TrashRequested(state.selection.clone()));
            } else if i.key_pressed(Key::Escape) {
                if self.active_menu.is_some()
                    || self.toolbar_overflow_open
                    || self.entry_context_menu.is_some()
                    || self.quick_context_menu.is_some()
                {
                    self.active_menu = None;
                    self.toolbar_overflow_open = false;
                    self.entry_context_menu = None;
                    self.quick_context_menu = None;
                } else if self.filter_bar_open {
                    intents.push(ManagerUiIntent::ClearOrCloseFilter);
                } else if !state.selection.is_empty() {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::Select {
                        paths: Vec::new(),
                    }));
                }
            } else if i.key_pressed(Key::Enter) && state.selection.len() == 1 {
                if let Some(entry) = filtered.iter().find(|e| e.path == state.selection[0]) {
                    intents.push(ManagerUiIntent::EntryDoubleClicked {
                        path: entry.path.clone(),
                        is_dir: entry.is_dir,
                        is_image: entry.is_image,
                    });
                }
            } else if (i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowDown))
                && !filtered.is_empty()
            {
                let next_idx = state
                    .selection
                    .last()
                    .and_then(|sel| filtered.iter().position(|e| &e.path == sel))
                    .map(|idx| (idx + 1).min(filtered.len() - 1))
                    .unwrap_or(0);
                intents.push(ManagerUiIntent::EntryClicked {
                    path: filtered[next_idx].path.clone(),
                    ctrl: false,
                    shift: false,
                });
            } else if (i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowUp))
                && !filtered.is_empty()
            {
                let prev_idx = state
                    .selection
                    .last()
                    .and_then(|sel| filtered.iter().position(|e| &e.path == sel))
                    .map(|idx| idx.saturating_sub(1))
                    .unwrap_or(0);
                intents.push(ManagerUiIntent::EntryClicked {
                    path: filtered[prev_idx].path.clone(),
                    ctrl: false,
                    shift: false,
                });
            }
        });
    }

    fn mint_activation_token(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        app_id: Option<&str>,
    ) -> Option<String> {
        if !ctx.input(|i| i.focused) {
            return None;
        }
        let win = frame.winit_window();
        self.focus_helper.request_activation_token(win, app_id)
    }

    fn process_intents(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        state: &ManagerState,
        filtered: &[&ManagerEntry],
        intents: Vec<ManagerUiIntent>,
    ) {
        if intents.is_empty() {
            return;
        }
        for intent in intents {
            match intent {
                ManagerUiIntent::OpenFolderDialogRequested => {
                    let start = state.current_folder.as_deref().map(PathBuf::from);
                    self.open_folder_dialog
                        .pick_folder(ctx, "Open Folder", start);
                }
                ManagerUiIntent::TogglePathEdit(editing) => {
                    self.path_editing = editing;
                    if editing {
                        self.folder_input = state.current_folder.clone().unwrap_or_default();
                        self.request_path_focus = true;
                    }
                }
                ManagerUiIntent::FolderInputChanged(val) => {
                    self.folder_input = val;
                }
                ManagerUiIntent::SubmitFolderInput => {
                    self.path_editing = false;
                    let trimmed = self.folder_input.trim().to_owned();
                    if !trimmed.is_empty() {
                        self.dispatch_cmd(ManagerCommand::OpenFolder { path: trimmed });
                    }
                }
                ManagerUiIntent::ToggleFilterBar => {
                    self.filter_bar_open = !self.filter_bar_open;
                    if self.filter_bar_open {
                        self.request_filter_focus = true;
                    }
                }
                ManagerUiIntent::ToggleThumbnails => {
                    self.prefs.show_thumbnails = !self.prefs.show_thumbnails;
                    if !self.prefs.show_thumbnails {
                        self.thumb_coord.clear_queue();
                    }
                }
                ManagerUiIntent::FilterQueryChanged(q) => {
                    self.filter_query = q;
                }
                ManagerUiIntent::ClearOrCloseFilter => {
                    if !self.filter_query.is_empty() {
                        self.filter_query.clear();
                        if let Some(sel) = state.selection.first() {
                            self.pending_reveal_path = Some(sel.clone());
                        }
                    } else {
                        self.filter_bar_open = false;
                    }
                }
                ManagerUiIntent::CopyFilesRequested(paths) => {
                    self.copied_files_clipboard = paths.iter().map(PathBuf::from).collect();
                    let text = paths.join("\n");
                    let _ = self.clipboard.copy_text(ctx, &text);
                    self.status_notice = Some(format!(
                        "Copied {} item(s) to clipboard",
                        self.copied_files_clipboard.len()
                    ));
                }
                ManagerUiIntent::PasteFilesRequested => {
                    let Some(cur_dir) = state.current_folder.as_deref() else {
                        continue;
                    };
                    if self.copied_files_clipboard.is_empty() {
                        self.status_notice = Some("Clipboard has no copied files".to_owned());
                        continue;
                    }
                    let dest = Path::new(cur_dir);
                    let mut pasted = 0usize;
                    let mut last_err = None;
                    for src in &self.copied_files_clipboard {
                        if let Err(e) = copy_file_to_dir(src, dest, false) {
                            last_err = Some(e);
                        } else {
                            pasted += 1;
                        }
                    }
                    self.dispatch_cmd(ManagerCommand::Refresh);
                    self.status_notice = Some(match last_err {
                        Some(err) if pasted == 0 => format!("Paste failed: {err}"),
                        Some(err) => format!("Pasted {pasted} file(s) ({err})"),
                        None => format!("Pasted {pasted} file(s)"),
                    });
                }
                ManagerUiIntent::CopyImageContentRequested(path) => {
                    match decode_rgba8_with_options(
                        Path::new(&path),
                        &DecodeLimits::default(),
                        true,
                    ) {
                        Ok(img) => {
                            match self
                                .clipboard
                                .copy_rgba_image(img.width, img.height, &img.rgba8)
                            {
                                Ok(()) => {
                                    self.status_notice = Some("Copied image pixels".to_owned())
                                }
                                Err(e) => self.status_notice = Some(format!("Copy failed: {e}")),
                            }
                        }
                        Err(e) => self.status_notice = Some(format!("Decode failed: {e}")),
                    }
                }
                ManagerUiIntent::CopyPathRequested(path) => {
                    let _ = self.clipboard.copy_text(ctx, &path);
                    self.status_notice = Some(format!("Copied path: {path}"));
                }
                ManagerUiIntent::RevealInFolderRequested(path) => {
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageManager"),
                    );
                    if let Err(e) = launch_manager_companion_manager(
                        &self.config.apps.manager,
                        Path::new(&path),
                        token.as_deref(),
                    ) {
                        self.status_notice = Some(format!("Reveal failed: {e}"));
                    }
                }
                ManagerUiIntent::StartRenameRequested(path) => {
                    let name = Path::new(&path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_owned();
                    self.rename_target_path = path;
                    self.rename_input = name;
                    self.rename_modal_open = true;
                    self.rename_focus_next = true;
                }
                ManagerUiIntent::StartNewFolderRequested => {
                    if state.current_folder.is_some() {
                        self.new_folder_input = "New Folder".to_owned();
                        self.new_folder_modal_open = true;
                        self.new_folder_focus_next = true;
                    }
                }
                ManagerUiIntent::CopyToRequested(paths) => {
                    self.pending_copy_paths = Some(paths);
                    let start = state.current_folder.as_deref().map(PathBuf::from);
                    self.copy_to_dialog
                        .pick_folder(ctx, "Copy To Folder", start);
                }
                ManagerUiIntent::MoveToRequested(paths) => {
                    self.pending_move_paths = Some(paths);
                    let start = state.current_folder.as_deref().map(PathBuf::from);
                    self.move_to_dialog
                        .pick_folder(ctx, "Move To Folder", start);
                }
                ManagerUiIntent::DuplicateRequested(paths) => {
                    self.dispatch_cmd(ManagerCommand::DuplicatePaths { paths });
                }
                ManagerUiIntent::TrashRequested(paths) => {
                    for p in &paths {
                        self.thumb_pool.invalidate_path(Path::new(p));
                        self.thumb_coord.invalidate_path(Path::new(p));
                    }
                    self.dispatch_cmd(ManagerCommand::Trash { paths });
                }
                ManagerUiIntent::DeletePermanentlyPrompt(paths) => {
                    self.delete_confirm_paths = paths;
                    self.delete_confirm_open = !self.delete_confirm_paths.is_empty();
                }
                ManagerUiIntent::OpenBatchDialog(kind, paths) => {
                    self.batch_dialog.open_for(kind, paths);
                }
                ManagerUiIntent::PluginActionsMenuClicked(unique_id) => {
                    let item = self
                        .plugin_bridge
                        .ensure_discovered(false)
                        .find_options_menu(&unique_id)
                        .cloned();
                    if let Some(item) = item {
                        match item.spec.kind {
                            fw_protocol::plugin::PluginOptionsMenuKind::OpenActionDialog {
                                action_id,
                                title,
                                confirm_label,
                                param_keys,
                                hook,
                            } => {
                                let rows = self
                                    .plugin_bridge
                                    .plugin_param_rows(&item.plugin_id, &param_keys);
                                self.plugin_action_dialog.open_for(
                                    item.plugin_id,
                                    action_id,
                                    hook,
                                    title.unwrap_or(item.plugin_name),
                                    confirm_label.unwrap_or_else(|| "Run".to_owned()),
                                    state.selection.clone(),
                                    rows,
                                );
                            }
                            fw_protocol::plugin::PluginOptionsMenuKind::RunAction {
                                action_id,
                                hook,
                            } => {
                                let eligible = eligible_raster_paths(&state.selection);
                                if !eligible.is_empty() {
                                    let repaint_ctx = ctx.clone();
                                    let context = fw_protocol::plugin::PluginActionContext {
                                        file_paths: eligible.iter().map(PathBuf::from).collect(),
                                        selection_count: eligible.len(),
                                        ..Default::default()
                                    };
                                    match self.plugin_bridge.invoke_action_with_params(
                                        &item.plugin_id,
                                        action_id,
                                        hook,
                                        std::collections::BTreeMap::new(),
                                        context,
                                        Arc::new(move || repaint_ctx.request_repaint()),
                                    ) {
                                        Ok(_) => {
                                            self.status_notice =
                                                Some("Running plugin action…".to_owned());
                                        }
                                        Err(err) => {
                                            self.status_notice =
                                                Some(format!("Plugin error: {err}"));
                                        }
                                    }
                                }
                            }
                            fw_protocol::plugin::PluginOptionsMenuKind::OpenPluginSettings => {
                                self.prefs.settings_tab = 4;
                                self.prefs.show_settings_dialog = true;
                            }
                            _ => {}
                        }
                    }
                }
                ManagerUiIntent::OpenInViewerRequested(path) => {
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageViewer"),
                    );
                    match launch_manager_companion_viewer(
                        &self.config.apps.viewer,
                        Path::new(&path),
                        token.as_deref(),
                    ) {
                        Ok(()) => {
                            self.status_notice = Some(format!("Opened in Image Viewer: {path}"))
                        }
                        Err(e) => self.status_notice = Some(e),
                    }
                }
                ManagerUiIntent::EditInEditorRequested(path) => {
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageEditor"),
                    );
                    match launch_manager_companion_editor(
                        &self.config.apps.editor,
                        Path::new(&path),
                        token.as_deref(),
                    ) {
                        Ok(()) => {
                            self.status_notice = Some(format!("Opened in Image Editor: {path}"))
                        }
                        Err(e) => self.status_notice = Some(e),
                    }
                }
                ManagerUiIntent::OpenExternallyRequested(path) => {
                    if let Err(e) = open_externally_system(Path::new(&path)) {
                        self.status_notice = Some(format!("Open failed: {e}"));
                    }
                }
                ManagerUiIntent::OpenWithRequested(path) => {
                    self.open_with_dialog.open_with(ctx, PathBuf::from(path));
                }
                ManagerUiIntent::ToggleFolderExpand(path) => {
                    if !self.expanded_folders.remove(&path) {
                        self.expanded_folders.insert(path.clone());
                        self.load_subfolders_for(&path, state.show_hidden);
                    }
                }
                ManagerUiIntent::EntryClicked { path, ctrl, shift } => {
                    let next_sel = if shift && let Some(anchor) = &self.selection_anchor {
                        let a_idx = filtered.iter().position(|e| &e.path == anchor);
                        let b_idx = filtered.iter().position(|e| e.path == path);
                        if let (Some(a), Some(b)) = (a_idx, b_idx) {
                            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                            filtered[lo..=hi].iter().map(|e| e.path.clone()).collect()
                        } else {
                            vec![path.clone()]
                        }
                    } else if ctrl {
                        let mut cur = state.selection.clone();
                        if let Some(pos) = cur.iter().position(|p| p == &path) {
                            cur.remove(pos);
                        } else {
                            cur.push(path.clone());
                        }
                        self.selection_anchor = Some(path);
                        cur
                    } else {
                        self.selection_anchor = Some(path.clone());
                        vec![path]
                    };
                    self.dispatch_cmd(ManagerCommand::Select { paths: next_sel });
                }
                ManagerUiIntent::EntryDoubleClicked {
                    path,
                    is_dir,
                    is_image,
                } => {
                    if is_dir {
                        self.dispatch_cmd(ManagerCommand::OpenFolder { path });
                    } else if is_image {
                        let token = self.mint_activation_token(
                            ctx,
                            frame,
                            Some("io.github.tienv2i.Photon.ImageViewer"),
                        );
                        if let Err(e) = launch_manager_companion_viewer(
                            &self.config.apps.viewer,
                            Path::new(&path),
                            token.as_deref(),
                        ) {
                            self.status_notice = Some(e);
                        }
                    } else if let Err(e) = open_externally_system(Path::new(&path)) {
                        self.status_notice = Some(format!("Open failed: {e}"));
                    }
                }
                ManagerUiIntent::OpenEntryContextMenu { path, pos } => {
                    if !state.selection.contains(&path) {
                        self.selection_anchor = Some(path.clone());
                        self.dispatch_cmd(ManagerCommand::Select {
                            paths: vec![path.clone()],
                        });
                    }
                    self.quick_context_menu = None;
                    self.entry_context_menu = Some((path, pos));
                }
                ManagerUiIntent::OpenQuickAccessContextMenu { path, pos } => {
                    self.entry_context_menu = None;
                    self.quick_context_menu = Some((path, pos));
                }
                ManagerUiIntent::ToggleExplorerRoot => {
                    self.prefs.explorer_show_root = !self.prefs.explorer_show_root;
                    self.sync_explorer_tree(state, true);
                }
                ManagerUiIntent::ToggleQuickAccessPanel => {
                    self.prefs.show_quick_access = !self.prefs.show_quick_access;
                }
                ManagerUiIntent::ToggleExplorerPanel => {
                    self.prefs.show_explorer = !self.prefs.show_explorer;
                }
                ManagerUiIntent::TogglePreviewPanel => {
                    self.prefs.show_preview = !self.prefs.show_preview;
                }
                ManagerUiIntent::ToggleInfoPanel => {
                    self.prefs.show_info = !self.prefs.show_info;
                }
                ManagerUiIntent::ResetLayoutRequested => {
                    self.prefs.reset_layout();
                    self.config.manager.left_sidebar_width = 268;
                    self.config.manager.right_sidebar_width = 280;
                }
                ManagerUiIntent::ToggleFullscreen => {
                    self.is_fullscreen = !self.is_fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
                }
                ManagerUiIntent::SetThemeMode(mode) => {
                    self.prefs.theme_mode = mode;
                    self.apply_config_if_dirty(ctx);
                }
                ManagerUiIntent::OpenSettings => {
                    self.prefs.show_settings_dialog = !self.prefs.show_settings_dialog;
                }
                ManagerUiIntent::OpenShortcuts => {
                    self.shortcuts_modal_open = true;
                }
                ManagerUiIntent::SelectAllRequested => {
                    let all: Vec<String> = filtered.iter().map(|e| e.path.clone()).collect();
                    self.dispatch_cmd(ManagerCommand::Select { paths: all });
                }
                ManagerUiIntent::LocateSelectedRequested => {
                    if let Some(sel) = state.selection.first() {
                        self.pending_reveal_path = Some(sel.clone());
                    }
                }
                ManagerUiIntent::QuitRequested => {
                    let _ = self.quit_tx.send(true);
                    self.close_sent = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ManagerUiIntent::Domain(cmd) => {
                    if matches!(cmd, ManagerCommand::Refresh) {
                        self.thumb_pool.clear();
                        self.thumb_coord.clear_memory();
                    }
                    self.dispatch_cmd(cmd);
                }
            }
        }
        ctx.request_repaint();
    }

    fn drain_debug_channel(&mut self) {
        while let Ok(cmd) = self.debug_rx.try_recv() {
            match cmd {
                GuiDebugCommand::CaptureScreenshot { request, reply } => {
                    let now = Instant::now();
                    let deadline =
                        now + Duration::from_millis(request.timeout_ms.clamp(50, 30_000));
                    self.pending_screenshots.push_back(PendingScreenshot {
                        request,
                        enqueued_at: now,
                        deadline,
                        reply,
                    });
                }
                GuiDebugCommand::CaptureUiTree { reply } => {
                    self.pending_ui_trees.push(reply);
                }
                GuiDebugCommand::PerformAction { request, reply } => {
                    self.pending_actions.push((request, reply));
                }
                GuiDebugCommand::ResizeWindow { request, reply } => {
                    let min_w = f32::from(self.config.manager.min_width_pt.max(480));
                    let min_h = f32::from(self.config.manager.min_height_pt.max(360));
                    let spec = WindowCommandSpec::Resize(WindowResizeSpec {
                        width: request.width,
                        height: request.height,
                        unit: match request.unit {
                            ResizeUnit::Px => WindowResizeUnit::PhysicalPx,
                            ResizeUnit::Pt => WindowResizeUnit::LogicalPt,
                        },
                        unmaximize: request.unmaximize,
                        allow_below_min: request.allow_below_min,
                        min_inner_size_pt: [min_w, min_h],
                        timeout: Duration::from_millis(request.timeout_ms.clamp(50, 30_000)),
                    });
                    if let Some(WindowCommandOutcome::Failed { code, message }) =
                        self.window_ctl.enqueue(spec)
                    {
                        let _ = reply.send(Err(ProtocolError::new(code, message)));
                    } else {
                        self.pending_window_cmd = Some(PendingWindowReply::Geometry {
                            request_id: request.request_id,
                            reply,
                        });
                    }
                }
                GuiDebugCommand::WindowControl { request, reply } => {
                    if matches!(
                        request.action,
                        WindowControlAction::WakeUp | WindowControlAction::Restore
                    ) {
                        if let Some(tok) =
                            request.activation_token.as_ref().filter(|t| !t.is_empty())
                            && let Ok(mut g) = self.pending_activation_token.lock()
                        {
                            *g = Some(tok.clone());
                        }
                        self.focus_seq.fetch_add(1, Ordering::Relaxed);
                    }
                    let spec = WindowCommandSpec::Control {
                        kind: match request.action {
                            WindowControlAction::WakeUp => WindowControlKind::WakeUp,
                            WindowControlAction::Restore => WindowControlKind::Restore,
                            WindowControlAction::Unmaximize => WindowControlKind::Unmaximize,
                            WindowControlAction::Maximize => WindowControlKind::Maximize,
                            WindowControlAction::Minimize => WindowControlKind::Minimize,
                        },
                        timeout: Duration::from_millis(request.timeout_ms.clamp(50, 30_000)),
                    };
                    if let Some(WindowCommandOutcome::Failed { code, message }) =
                        self.window_ctl.enqueue(spec)
                    {
                        let _ = reply.send(Err(ProtocolError::new(code, message)));
                    } else {
                        self.pending_window_cmd = Some(PendingWindowReply::Geometry {
                            request_id: request.request_id,
                            reply,
                        });
                    }
                }
            }
        }
    }

    fn service_debug_waiters(&mut self, ctx: &egui::Context, state: &ManagerState) {
        for ev in self.plugin_bridge.drain_events() {
            match ev {
                fw_shell::plugin::PluginActionEvent::Progress { progress, .. } => {
                    self.status_notice = Some(if progress.message.is_empty() {
                        format!("{} ({:.0}%)", progress.stage, progress.percent)
                    } else {
                        progress.message
                    });
                }
                fw_shell::plugin::PluginActionEvent::Finished { outcome, .. } => match outcome {
                    fw_shell::plugin::PluginActionOutcome::ActionResult(res) => {
                        for p in &res.open_paths {
                            self.thumb_pool.invalidate_path(p);
                            self.thumb_coord.invalidate_path(p);
                        }
                        if let Some(notice) = res.notice {
                            self.status_notice = Some(notice.message);
                        }
                        self.dispatch_cmd(ManagerCommand::Refresh);
                    }
                    fw_shell::plugin::PluginActionOutcome::Failed { message, .. } => {
                        self.status_notice = Some(format!("Plugin error: {message}"));
                    }
                    fw_shell::plugin::PluginActionOutcome::Cancelled => {
                        self.status_notice = Some("Plugin action cancelled.".to_owned());
                    }
                    fw_shell::plugin::PluginActionOutcome::RegionResult(_) => {}
                },
            }
        }

        if let Some(outcome) = self.window_ctl.step(ctx)
            && let Some(pending) = self.pending_window_cmd.take()
        {
            match (outcome, pending) {
                (
                    WindowCommandOutcome::Completed(snap),
                    PendingWindowReply::Geometry { request_id, reply },
                ) => {
                    let _ = reply.send(Ok(WindowGeometryReport {
                        request_id,
                        window_id: "root".to_owned(),
                        width_px: snap.width_px,
                        height_px: snap.height_px,
                        width_pt: snap.width_pt,
                        height_pt: snap.height_pt,
                        pixels_per_point: snap.pixels_per_point,
                        visible: snap.visible,
                        minimized: snap.minimized,
                        maximized: snap.maximized,
                        fullscreen: snap.fullscreen,
                        focused: snap.focused,
                        elapsed_ms: snap.elapsed_ms,
                    }));
                }
                (WindowCommandOutcome::Completed(_), PendingWindowReply::Action { reply }) => {
                    let _ = reply.send(Ok(true));
                }
                (
                    WindowCommandOutcome::Failed { code, message },
                    PendingWindowReply::Geometry { reply, .. },
                ) => {
                    let _ = reply.send(Err(ProtocolError::new(code, message)));
                }
                (
                    WindowCommandOutcome::Failed { code, message },
                    PendingWindowReply::Action { reply },
                ) => {
                    let _ = reply.send(Err(ProtocolError::new(code, message)));
                }
            }
        }

        let now = Instant::now();
        for (req, reply) in std::mem::take(&mut self.pending_actions) {
            if req.target_id == "window-root" || req.target_id == "root" {
                let min_w = f32::from(self.config.manager.min_width_pt.max(480));
                let min_h = f32::from(self.config.manager.min_height_pt.max(360));
                let spec = if let Some(rest) = req.action.strip_prefix("resize_pt:") {
                    parse_resize_spec(
                        rest,
                        WindowResizeUnit::LogicalPt,
                        [min_w, min_h],
                        req.timeout_ms,
                    )
                } else if let Some(rest) = req
                    .action
                    .strip_prefix("resize_px:")
                    .or_else(|| req.action.strip_prefix("resize:"))
                {
                    parse_resize_spec(
                        rest,
                        WindowResizeUnit::PhysicalPx,
                        [min_w, min_h],
                        req.timeout_ms,
                    )
                } else {
                    match req.action.as_str() {
                        "wake_up" => Some(WindowCommandSpec::Control {
                            kind: WindowControlKind::WakeUp,
                            timeout: Duration::from_millis(req.timeout_ms.clamp(50, 30_000)),
                        }),
                        "restore" => Some(WindowCommandSpec::Control {
                            kind: WindowControlKind::Restore,
                            timeout: Duration::from_millis(req.timeout_ms.clamp(50, 30_000)),
                        }),
                        "unmaximize" => Some(WindowCommandSpec::Control {
                            kind: WindowControlKind::Unmaximize,
                            timeout: Duration::from_millis(req.timeout_ms.clamp(50, 30_000)),
                        }),
                        _ => None,
                    }
                };
                match spec {
                    Some(spec) => {
                        if let Some(WindowCommandOutcome::Failed { code, message }) =
                            self.window_ctl.enqueue(spec)
                        {
                            let _ = reply.send(Err(ProtocolError::new(code, message)));
                        } else {
                            self.pending_window_cmd = Some(PendingWindowReply::Action { reply });
                            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                            ctx.request_repaint();
                        }
                    }
                    None => {
                        let _ = reply.send(Err(ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!("unsupported window action: {}", req.action),
                        )));
                    }
                }
                continue;
            }
            let Some(node) = self.last_nodes.iter().find(|n| n.id == req.target_id) else {
                let _ = reply.send(Err(ProtocolError::new(
                    ERR_TARGET_UNAVAILABLE,
                    format!("semantic node '{}' not found", req.target_id),
                )));
                continue;
            };
            if !node.enabled {
                let _ = reply.send(Ok(false));
                continue;
            }
            let Some(rect) = node.rect else {
                let _ = reply.send(Err(ProtocolError::new(
                    ERR_TARGET_UNAVAILABLE,
                    format!("semantic node '{}' has no bounds", req.target_id),
                )));
                continue;
            };
            let pos = rect.center();
            match req.action.as_str() {
                "click" => {
                    self.injected_events.push(egui::Event::PointerMoved(pos));
                    self.injected_events.push(egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    });
                    self.injected_events.push(egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint();
                    let _ = reply.send(Ok(true));
                }
                "double_click" => {
                    self.injected_events.push(egui::Event::PointerMoved(pos));
                    for _ in 0..2 {
                        self.injected_events.push(egui::Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        });
                        self.injected_events.push(egui::Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed: false,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint();
                    let _ = reply.send(Ok(true));
                }
                other => {
                    let _ = reply.send(Err(ProtocolError::new(
                        ERR_INVALID_REQUEST,
                        format!("unsupported GUI action: {other}"),
                    )));
                }
            }
        }

        if !self.pending_ui_trees.is_empty() && self.frame_id >= 1 {
            let win_sz = ctx.content_rect().size();
            let nodes: Vec<SemanticNode> = self
                .last_nodes
                .iter()
                .map(|n| SemanticNode {
                    id: n.id.clone(),
                    role: n.role.clone(),
                    label: n.label.clone(),
                    bounds: n.rect.map(|r| RectBounds {
                        x: r.min.x,
                        y: r.min.y,
                        width: r.width(),
                        height: r.height(),
                    }),
                    enabled: n.enabled,
                    selected: n.selected,
                    visible: n.visible,
                    value: n.value.clone(),
                })
                .collect();
            let report = UiTreeReport {
                window_id: "root".to_owned(),
                captured_at_ms: now_ms(),
                frame_id: self.frame_id,
                rendered_revision: state.revision,
                rendered_generation: state.listing_epoch,
                window_size: [win_sz.x.round() as u32, win_sz.y.round() as u32],
                pixels_per_point: self.last_ppp,
                scope_note: "application-declared semantic UI descriptors".to_owned(),
                nodes,
            };
            for reply in self.pending_ui_trees.drain(..) {
                let _ = reply.send(Ok(report.clone()));
            }
        }

        let mut still = VecDeque::new();
        while let Some(item) = self.pending_screenshots.pop_front() {
            let rev_ok = item
                .request
                .min_revision
                .is_none_or(|min_r| state.revision >= min_r);
            let gen_ok = item
                .request
                .min_generation
                .is_none_or(|min_g| state.listing_epoch >= min_g);
            if self.frame_id >= 1 && rev_ok && gen_ok {
                let req_id = item.request.request_id.clone();
                let rendered_rev = state.revision;
                let rendered_gen = state.listing_epoch;
                let frame_id = self.frame_id;
                let enqueued_at = item.enqueued_at;
                let dir = self.paths.screenshot_dir.clone();
                let rt = self.rt_handle.clone();
                let reply = item.reply;
                request_viewport_screenshot(ctx, move |raw| {
                    rt.spawn_blocking(move || {
                        let latency_ms = enqueued_at.elapsed().as_secs_f64() * 1000.0;
                        let res = (|| -> Result<ScreenshotArtifact, ProtocolError> {
                            let png_bytes = encode_png_rgba8(raw.width, raw.height, &raw.rgba8)
                                .map_err(|e| ProtocolError::new("encode_error", e.to_string()))?;
                            if png_bytes.len() > MAX_SCREENSHOT_ARTIFACT_BYTES {
                                return Err(ProtocolError::new(
                                    "artifact_too_large",
                                    "screenshot exceeds byte cap",
                                ));
                            }
                            let name = format!("manager-shot-{}.png", now_ms());
                            let artifact_path = dir.join(name);
                            write_bytes_atomically(&png_bytes, &artifact_path).map_err(|e| {
                                ProtocolError::new("artifact_io_error", e.to_string())
                            })?;
                            Ok(ScreenshotArtifact {
                                request_id: req_id,
                                window_id: "root".to_owned(),
                                captured_at_ms: now_ms(),
                                width: raw.width,
                                height: raw.height,
                                encoding: "png".to_owned(),
                                artifact_path: artifact_path.to_string_lossy().into_owned(),
                                byte_len: png_bytes.len() as u64,
                                frame_id,
                                rendered_revision: Some(rendered_rev),
                                rendered_generation: Some(rendered_gen),
                                capture_latency_ms: latency_ms,
                                scope_note: "egui OpenGL viewport framebuffer".to_owned(),
                            })
                        })();
                        let _ = reply.send(res);
                    });
                });
            } else if now >= item.deadline {
                let _ = item.reply.send(Err(ProtocolError::new(
                    ERR_BARRIER_UNMET,
                    "screenshot barrier unmet",
                )));
            } else {
                still.push_back(item);
            }
        }
        if !still.is_empty()
            || !self.pending_actions.is_empty()
            || self.pending_window_cmd.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.pending_screenshots = still;
    }

    fn service_focus_request(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        self.focus_helper.sync_attention_state(ctx);
        let seq = self.focus_seq.load(Ordering::Acquire);
        if seq != self.handled_focus_seq {
            self.handled_focus_seq = seq;
            let token = self
                .pending_activation_token
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            let winit_win = frame.winit_window();
            if let Some(win) = &winit_win {
                win.set_visible(true);
                win.set_minimized(false);
                win.focus_window();
            }
            self.focus_helper.restore_and_focus(ctx, winit_win, token);
        }
    }
}

impl eframe::App for ManagerEguiApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        comp_egui_kit::PaletteTokens::app_clear_color(visuals)
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !self.injected_events.is_empty() {
            raw_input.events.append(&mut self.injected_events);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.service_focus_request(ctx, frame);
        if *self.quit_rx.borrow() && !self.close_sent {
            self.close_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.drain_debug_channel();
        if !self.pending_screenshots.is_empty()
            || !self.pending_ui_trees.is_empty()
            || !self.pending_actions.is_empty()
            || self.pending_window_cmd.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.service_focus_request(&ctx, frame);
        self.thumb_coord.set_repaint_ctx(ctx.clone());
        self.frame_id += 1;
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            let ms = self.milestones.mark_gui_frame_ready();
            tracing::info!(target: "manager::perf", elapsed_ms = ms, "gui_frame_ready");
        }

        let _ = self.thumb_coord.poll_completions();
        self.thumb_pool.begin_frame();

        let state = self.state_rx.borrow().clone();
        self.refresh_folder_children_if_needed(&state);

        let scale = self.current_scale_state(&ctx);
        self.theme_ctl.sync(
            &ctx,
            self.prefs.theme_mode,
            scale.effective_font_scale,
            &self.active_font.egui_family,
        );
        comp_egui_kit::set_use_svg_icons(&ctx, self.prefs.use_svg_icons);
        comp_egui_kit::apply_anti_aliasing(&ctx, self.prefs.anti_aliasing);

        let diag_snapshot = self.thumb_coord.diagnostics(
            self.thumb_pool.entry_count(),
            self.thumb_pool.used_bytes(),
            self.thumb_pool.last_frame_uploads(),
        );
        if let Ok(mut g) = self.thumb_diag_slot.lock() {
            *g = diag_snapshot.clone();
        }

        let (mut filtered, mut regex_err) = filter_entries(
            &state,
            &self.filter_query,
            self.filter_case_sensitive,
            self.filter_regex,
        );
        if let Some(rev) = &self.pending_reveal_path
            && !self.filter_query.is_empty()
            && state.entries.iter().any(|e| &e.path == rev)
            && !filtered.iter().any(|e| &e.path == rev)
        {
            self.filter_query.clear();
            let (f2, r2) = filter_entries(
                &state,
                &self.filter_query,
                self.filter_case_sensitive,
                self.filter_regex,
            );
            filtered = f2;
            regex_err = r2;
        }

        let content_rect = ctx.content_rect();
        let mut semantics = SemanticCollector::new();
        let mut intents = Vec::new();

        // Docked Top Menu Bar + Quick Actions (`Panel::top` when windowed, auto-hide overlay in fullscreen)
        let plugin_busy_bar = self.plugin_bridge.is_busy();
        let plugin_actions: Vec<PluginActionsMenuEntry> = {
            let catalog = self.plugin_bridge.ensure_discovered(false);
            catalog
                .options_menus_for_surface(&fw_protocol::plugin::PluginOptionsSurface::ActionsMenu)
                .into_iter()
                .map(|it| PluginActionsMenuEntry {
                    id: it.unique_id.clone(),
                    label: it.spec.label.clone(),
                    icon: it
                        .spec
                        .icon
                        .as_deref()
                        .and_then(comp_egui_kit::Icon::from_token),
                    enabled: !plugin_busy_bar,
                })
                .collect()
        };
        let mut bar_intents = render_top_bar(
            ui,
            &ctx,
            &state,
            &self.prefs,
            &self.config.quick_actions,
            &plugin_actions,
            self.filter_bar_open,
            self.is_fullscreen,
            &mut self.active_menu,
            &mut self.toolbar_overflow_open,
            self.last_sort_anchor,
            &mut semantics,
        );
        intents.append(&mut bar_intents);

        let sidebar_top_inset = if self.is_fullscreen { 8.0 } else { 4.0 };

        // Bottom Status Bar first so Sidebars & Central Panel respect exact bottom bounds
        egui::Panel::bottom("manager_status_panel")
            .frame(egui::Frame::NONE.fill(comp_egui_kit::active_palette(&ctx).bg_surface))
            .show_separator_line(true)
            .show(ui, |ui| {
                render_status_bar(
                    ui,
                    &state,
                    filtered.len(),
                    &diag_snapshot,
                    &scale,
                    self.status_notice.as_deref(),
                    &mut semantics,
                );
            });

        // Left Dockable Sidebar (Quick Access + Explorer)
        let left_default_w = f32::from(self.config.manager.left_sidebar_width).clamp(180.0, 520.0);
        let (left_w_used, mut left_intents) = render_left_sidebar(
            ui,
            &state,
            &mut self.prefs,
            left_default_w,
            sidebar_top_inset,
            8.0,
            &mut self.quick_access_editing,
            &self.expanded_folders,
            &self.folder_children,
            &mut semantics,
        );
        intents.append(&mut left_intents);
        if let Some(lw) = left_w_used {
            self.config.manager.left_sidebar_width = lw.round().clamp(170.0, 520.0) as u16;
        }

        // Right Dockable Sidebar (Preview + Info)
        let preview_tex = state
            .selection_info
            .as_ref()
            .filter(|s| s.is_image)
            .and_then(|s| {
                let p = Path::new(&s.path);
                let bucket_req = (320.0 * scale.effective_pixels_per_point).round() as u32;
                let bucket = comp_image::quantize_thumbnail_bucket(bucket_req);
                if let Some((h, dims)) = self.thumb_pool.get(p, bucket) {
                    return Some((h.id(), dims));
                }
                if let Some(ram) = self.thumb_coord.get_ram(p, bucket) {
                    return self
                        .thumb_pool
                        .get_or_upload_rgba(
                            &ctx,
                            p,
                            ram.bucket_px,
                            ram.width,
                            ram.height,
                            &ram.rgba8,
                            true,
                        )
                        .map(|(h, d)| (h.id(), d));
                }
                self.thumb_coord.schedule_demanded(
                    &[DemandedThumb {
                        path: p.to_path_buf(),
                        file_bytes: s.size,
                        modified_ms: s.modified_ms,
                        priority: 0,
                        requested_px: bucket,
                    }],
                    state.listing_epoch,
                );
                None
            });

        let right_default_w =
            f32::from(self.config.manager.right_sidebar_width).clamp(210.0, 560.0);
        let (right_w_used, mut right_intents) = render_right_sidebar(
            ui,
            &state,
            &mut self.prefs,
            right_default_w,
            sidebar_top_inset,
            8.0,
            preview_tex,
            &diag_snapshot,
        );
        intents.append(&mut right_intents);
        if let Some(rw) = right_w_used {
            self.config.manager.right_sidebar_width = rw.round().clamp(210.0, 560.0) as u16;
        }

        // Unified Center Workspace: Address/Controls Header + Filter Bar + Virtualized Grid/List/Details Canvas
        // rendered seamlessly inside ONE raised panel card (`pal.bg_surface`) matching surrounding sidebars.
        let mut visible_indices = Vec::new();
        let pal = active_palette(&ctx);
        let left_dock_visible = left_w_used.is_some();
        let right_dock_visible = right_w_used.is_some();
        let center_margin = Margin {
            left: if left_dock_visible { 0 } else { 8 },
            right: if right_dock_visible { 0 } else { 8 },
            top: sidebar_top_inset as i8,
            bottom: 8,
        };
        // Structural outer wrapper stays transparent over `bg_app` so it matches surrounding
        // sidebar gutters; only the inner workspace card carries `pal.bg_surface`.
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(egui::Color32::TRANSPARENT)
                    .inner_margin(center_margin),
            )
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(pal.bg_surface)
                    .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
                    .stroke(Stroke::new(1.0, pal.border))
                    .show(ui, |ui| {
                        // Keep the central card full-height even when the empty-folder stage renders
                        // without a populated Grid/List ScrollArea.
                        ui.set_min_size(ui.available_size());
                        let hdr_out = render_nav_and_filter_bar(
                            ui,
                            &state,
                            &mut self.path_editing,
                            &mut self.folder_input,
                            &mut self.request_path_focus,
                            self.filter_bar_open,
                            &mut self.filter_query,
                            &mut self.filter_case_sensitive,
                            &mut self.filter_regex,
                            &mut self.request_filter_focus,
                            filtered.len(),
                            state.entries.len(),
                            regex_err,
                            self.prefs.show_thumbnails,
                            &mut self.active_menu,
                            &mut semantics,
                        );
                        if let Some(sa) = hdr_out.sort_anchor {
                            self.last_sort_anchor = Some(sa);
                        }
                        let mut nav_intents = hdr_out.intents;
                        intents.append(&mut nav_intents);

                        let mut stage_demands: Vec<DemandedThumb> = Vec::new();
                        let mut idx_rank = 0usize;
                        let (vis, mut view_intents) = render_manager_stage(
                            ui,
                            &state,
                            self.prefs.show_thumbnails,
                            &filtered,
                            regex_err,
                            self.pending_reveal_path.as_deref(),
                            |path, req_px| {
                                let bucket = comp_image::quantize_thumbnail_bucket(req_px);
                                if let Some((h, dims)) = self.thumb_pool.get(path, bucket) {
                                    return Some((h.id(), dims));
                                }
                                if let Some(ram) = self.thumb_coord.get_ram(path, bucket) {
                                    return self
                                        .thumb_pool
                                        .get_or_upload_rgba(
                                            &ctx,
                                            path,
                                            ram.bucket_px,
                                            ram.width,
                                            ram.height,
                                            &ram.rgba8,
                                            true,
                                        )
                                        .map(|(h, dims)| (h.id(), dims));
                                }
                                let (fb, mt) = filtered
                                    .iter()
                                    .find(|e| Path::new(&e.path) == path)
                                    .map(|e| (e.size, e.modified_ms))
                                    .unwrap_or((0, 0));
                                stage_demands.push(DemandedThumb {
                                    path: path.to_path_buf(),
                                    file_bytes: fb,
                                    modified_ms: mt,
                                    priority: idx_rank,
                                    requested_px: req_px,
                                });
                                idx_rank += 1;
                                None
                            },
                            &mut semantics,
                        );
                        visible_indices = vis;
                        intents.append(&mut view_intents);
                        if let Some(rev) = &self.pending_reveal_path
                            && filtered.iter().any(|e| &e.path == rev)
                        {
                            self.pending_reveal_path = None;
                        }

                        if !stage_demands.is_empty() {
                            self.thumb_coord
                                .schedule_demanded(&stage_demands, state.listing_epoch);
                        }
                    });
            });

        // Right-Click Entry Context Menu (`popup_menu`)
        if let Some((target_path, pos)) = self.entry_context_menu.clone() {
            let entry = state.entries.iter().find(|e| e.path == target_path);
            let is_dir = entry.is_some_and(|e| e.is_dir);
            let is_image = entry.is_some_and(|e| e.is_image);
            let is_fav = state.favorites.iter().any(|f| f == &target_path);
            let sel_paths = if state.selection.contains(&target_path) && state.selection.len() > 1 {
                state.selection.clone()
            } else {
                vec![target_path.clone()]
            };

            let mut menu_items = Vec::new();
            let pin_label = if is_fav {
                "Unpin from Quick Access"
            } else {
                "Pin to Quick Access"
            };
            if is_dir {
                menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-open-folder",
                    label: "Open Folder",
                    shortcut: "Enter",
                    icon: Some(Icon::FolderOpen),
                    enabled: true,
                    danger: false,
                    active: false,
                }));
                menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-pin-fav",
                    label: pin_label,
                    shortcut: "",
                    icon: Some(if is_fav { Icon::PinOff } else { Icon::Star }),
                    enabled: true,
                    danger: false,
                    active: is_fav,
                }));
            } else {
                if is_image {
                    menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                        id: "ctx-view",
                        label: "Open in Image Viewer",
                        shortcut: "Enter",
                        icon: Some(Icon::Viewer),
                        enabled: true,
                        danger: false,
                        active: false,
                    }));
                    menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                        id: "ctx-edit",
                        label: "Edit Image",
                        shortcut: "",
                        icon: Some(Icon::Edit),
                        enabled: true,
                        danger: false,
                        active: false,
                    }));
                } else {
                    menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                        id: "ctx-open-ext",
                        label: "Open with Default App",
                        shortcut: "",
                        icon: Some(Icon::ExternalOpen),
                        enabled: true,
                        danger: false,
                        active: false,
                    }));
                }
                menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-open-with",
                    label: "Open With...",
                    shortcut: "",
                    icon: Some(Icon::Settings),
                    enabled: true,
                    danger: false,
                    active: false,
                }));
            }
            menu_items.push(PopupMenuEntry::Separator);
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-copy",
                label: "Copy",
                shortcut: "Ctrl+C",
                icon: Some(Icon::Copy),
                enabled: true,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-paste",
                label: "Paste",
                shortcut: "Ctrl+V",
                icon: Some(Icon::Paste),
                enabled: state.current_folder.is_some() && !self.copied_files_clipboard.is_empty(),
                danger: false,
                active: false,
            }));
            if is_image {
                menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-copy-img",
                    label: "Copy Image Pixels",
                    shortcut: "",
                    icon: Some(Icon::ImageFile),
                    enabled: true,
                    danger: false,
                    active: false,
                }));
            }
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-copy-path",
                label: "Copy Path",
                shortcut: "",
                icon: Some(Icon::CopyPath),
                enabled: true,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-reveal",
                label: "Reveal in File Manager",
                shortcut: "",
                icon: Some(Icon::FolderOpen),
                enabled: true,
                danger: false,
                active: false,
            }));
            let ctx_more_tools = [
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-more-open-folder",
                    label: "Open Folder…",
                    shortcut: "Ctrl+O",
                    icon: Some(Icon::FolderOpen),
                    enabled: true,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-more-new-folder",
                    label: "New Folder…",
                    shortcut: "Ctrl+Shift+N",
                    icon: Some(Icon::Folder),
                    enabled: true,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-more-filter",
                    label: "Filter Bar",
                    shortcut: "Ctrl+F",
                    icon: Some(Icon::Search),
                    enabled: true,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-more-thumbs",
                    label: "Thumbnails",
                    shortcut: "",
                    icon: Some(Icon::ImageFile),
                    enabled: true,
                    danger: false,
                    active: self.prefs.show_thumbnails,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "ctx-more-select-all",
                    label: "Select All",
                    shortcut: "Ctrl+A",
                    icon: Some(Icon::Check),
                    enabled: true,
                    danger: false,
                    active: false,
                }),
            ];
            menu_items.push(PopupMenuEntry::Submenu {
                id: "ctx-more-tools",
                label: "More Tools",
                icon: Some(Icon::Settings),
                enabled: true,
                items: &ctx_more_tools,
            });
            menu_items.push(PopupMenuEntry::Separator);
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-rename",
                label: "Rename",
                shortcut: "F2",
                icon: Some(Icon::Rename),
                enabled: sel_paths.len() == 1,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-duplicate",
                label: "Duplicate",
                shortcut: "",
                icon: Some(Icon::Duplicate),
                enabled: !is_dir,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-copy-to",
                label: "Copy to...",
                shortcut: "",
                icon: Some(Icon::CopyTo),
                enabled: true,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-move-to",
                label: "Move to...",
                shortcut: "",
                icon: Some(Icon::MoveTo),
                enabled: true,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Separator);
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-trash",
                label: "Move to Trash",
                shortcut: "Del",
                icon: Some(Icon::Trash),
                enabled: true,
                danger: false,
                active: false,
            }));
            menu_items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "ctx-delete",
                label: "Delete Permanently",
                shortcut: "Shift+Del",
                icon: Some(Icon::DeleteForever),
                enabled: true,
                danger: true,
                active: false,
            }));

            let target_kind = if sel_paths.len() > 1 {
                fw_protocol::plugin::PluginContextTarget::ManagerMultiSelection
            } else if is_dir {
                fw_protocol::plugin::PluginContextTarget::ManagerFolder
            } else {
                fw_protocol::plugin::PluginContextTarget::ManagerImage
            };
            let mut owned_entries: Vec<OwnedPopupMenuEntry> = menu_items
                .into_iter()
                .map(OwnedPopupMenuEntry::from)
                .collect();

            // Separated Transform submenu (enabled only when >= 1 selected file is a writable raster image).
            let batch_stats = EligibilityStats::from_paths(&sel_paths);
            let batch_busy = state.active_batch.as_ref().is_some_and(|b| b.running);
            if batch_stats.eligible > 0 {
                let batch_enabled = !batch_busy;
                let batch_sub = OwnedPopupMenuEntry::submenu(
                    "ctx-batch-menu",
                    "Transform",
                    Some(Icon::Edit),
                    batch_enabled,
                    vec![
                        OwnedPopupMenuEntry::item(
                            OwnedPopupMenuItem::new("ctx-batch-rotate", "Rotate…")
                                .with_icon(Some(Icon::RotateRight))
                                .with_enabled(batch_enabled),
                        ),
                        OwnedPopupMenuEntry::item(
                            OwnedPopupMenuItem::new("ctx-batch-flip", "Flip…")
                                .with_icon(Some(Icon::FlipHorizontal))
                                .with_enabled(batch_enabled),
                        ),
                        OwnedPopupMenuEntry::item(
                            OwnedPopupMenuItem::new("ctx-batch-resize", "Resize…")
                                .with_icon(Some(Icon::Sliders))
                                .with_enabled(batch_enabled),
                        ),
                        OwnedPopupMenuEntry::item(
                            OwnedPopupMenuItem::new("ctx-batch-crop", "Crop…")
                                .with_icon(Some(Icon::Crop))
                                .with_enabled(batch_enabled),
                        ),
                    ],
                );
                owned_entries.push(OwnedPopupMenuEntry::Separator);
                owned_entries.push(batch_sub);
            }
            let plugin_busy = self.plugin_bridge.is_busy();
            let plugin_ctx_ids: Vec<String> = {
                let catalog = self.plugin_bridge.ensure_discovered(false);
                let items = catalog.context_menus_for_target(target_kind);
                let views: Vec<PluginContextMenuEntryView<'_>> = items
                    .iter()
                    .map(|it| PluginContextMenuEntryView {
                        id: it.unique_id.as_str(),
                        label: it.spec.label.as_str(),
                        shortcut: it.spec.shortcut.as_deref(),
                        icon: it.spec.icon.as_deref().and_then(Icon::from_token),
                        enabled: !plugin_busy,
                        active: false,
                        placement: match it.spec.placement {
                            fw_protocol::plugin::PluginContextPlacement::QuickAction => {
                                PluginContextMenuPlacement::QuickAction
                            }
                            fw_protocol::plugin::PluginContextPlacement::PluginsSubmenu => {
                                PluginContextMenuPlacement::PluginsSubmenu
                            }
                        },
                        submenu: it.spec.submenu.as_deref(),
                    })
                    .collect();
                let sections = build_plugin_context_menu_sections(&views);
                if !sections.quick_actions.is_empty() || sections.plugins_submenu.is_some() {
                    owned_entries.push(OwnedPopupMenuEntry::Separator);
                    owned_entries.extend(sections.quick_actions);
                    if let Some(sub) = sections.plugins_submenu {
                        owned_entries.push(sub);
                    }
                }
                items.into_iter().map(|it| it.unique_id.clone()).collect()
            };

            let mut open = true;
            let clicked = owned_popup_menu_with_options(
                &ctx,
                "manager_entry_ctx",
                pos,
                &owned_entries,
                &mut open,
                PopupMenuOptions::default(),
            )
            .clicked_id;
            if !open {
                self.entry_context_menu = None;
            }
            if let Some(id) = clicked {
                self.entry_context_menu = None;
                if plugin_ctx_ids.iter().any(|pid| pid == &id) {
                    let ctx_item = self
                        .plugin_bridge
                        .ensure_discovered(false)
                        .find_context_menu(&id)
                        .cloned();
                    if let Some(item) = ctx_item
                        && let fw_protocol::plugin::PluginActionTrigger::OpenActionDialog {
                            action_id,
                            title,
                            confirm_label,
                            param_keys,
                            hook,
                        } = item.spec.trigger
                    {
                        let rows = self
                            .plugin_bridge
                            .plugin_param_rows(&item.plugin_id, &param_keys);
                        self.plugin_action_dialog.open_for(
                            item.plugin_id,
                            action_id,
                            hook,
                            title.unwrap_or(item.plugin_name),
                            confirm_label.unwrap_or_else(|| "Run".to_owned()),
                            sel_paths,
                            rows,
                        );
                    } else {
                        let repaint_ctx = ctx.clone();
                        let eligible = eligible_raster_paths(&sel_paths);
                        let context = fw_protocol::plugin::PluginActionContext {
                            file_paths: eligible.iter().map(PathBuf::from).collect(),
                            selection_count: eligible.len(),
                            ..Default::default()
                        };
                        match self.plugin_bridge.invoke_context_menu_action(
                            &id,
                            context,
                            Arc::new(move || repaint_ctx.request_repaint()),
                        ) {
                            Ok(_) => {
                                self.status_notice = Some("Running plugin action…".to_owned());
                            }
                            Err(err) => {
                                self.status_notice = Some(format!("Plugin error: {err}"));
                            }
                        }
                    }
                } else {
                    match id.as_str() {
                        "ctx-open-folder" => {
                            intents.push(ManagerUiIntent::Domain(ManagerCommand::OpenFolder {
                                path: target_path,
                            }));
                        }
                        "ctx-pin-fav" => {
                            intents.push(ManagerUiIntent::Domain(if is_fav {
                                ManagerCommand::RemoveFavorite { path: target_path }
                            } else {
                                ManagerCommand::AddFavorite { path: target_path }
                            }));
                        }
                        "ctx-view" => {
                            intents.push(ManagerUiIntent::OpenInViewerRequested(target_path))
                        }
                        "ctx-edit" => {
                            intents.push(ManagerUiIntent::EditInEditorRequested(target_path))
                        }
                        "ctx-open-ext" => {
                            intents.push(ManagerUiIntent::OpenExternallyRequested(target_path));
                        }
                        "ctx-open-with" => {
                            intents.push(ManagerUiIntent::OpenWithRequested(target_path));
                        }
                        "ctx-copy" => intents.push(ManagerUiIntent::CopyFilesRequested(sel_paths)),
                        "ctx-paste" => intents.push(ManagerUiIntent::PasteFilesRequested),
                        "ctx-copy-img" => {
                            intents.push(ManagerUiIntent::CopyImageContentRequested(target_path));
                        }
                        "ctx-copy-path" => {
                            intents.push(ManagerUiIntent::CopyPathRequested(target_path))
                        }
                        "ctx-reveal" => {
                            intents.push(ManagerUiIntent::RevealInFolderRequested(target_path));
                        }
                        "ctx-more-open-folder" => {
                            intents.push(ManagerUiIntent::OpenFolderDialogRequested);
                        }
                        "ctx-more-new-folder" => {
                            intents.push(ManagerUiIntent::StartNewFolderRequested);
                        }
                        "ctx-more-filter" => intents.push(ManagerUiIntent::ToggleFilterBar),
                        "ctx-more-thumbs" => intents.push(ManagerUiIntent::ToggleThumbnails),
                        "ctx-more-select-all" => intents.push(ManagerUiIntent::SelectAllRequested),
                        "ctx-rename" => {
                            intents.push(ManagerUiIntent::StartRenameRequested(target_path));
                        }
                        "ctx-duplicate" => {
                            intents.push(ManagerUiIntent::DuplicateRequested(sel_paths))
                        }
                        "ctx-copy-to" => intents.push(ManagerUiIntent::CopyToRequested(sel_paths)),
                        "ctx-move-to" => intents.push(ManagerUiIntent::MoveToRequested(sel_paths)),
                        "ctx-trash" => intents.push(ManagerUiIntent::TrashRequested(sel_paths)),
                        "ctx-delete" => {
                            intents.push(ManagerUiIntent::DeletePermanentlyPrompt(sel_paths));
                        }
                        "ctx-batch-rotate" => {
                            intents.push(ManagerUiIntent::OpenBatchDialog(
                                manager_protocol::BatchActionKind::Rotate,
                                sel_paths,
                            ));
                        }
                        "ctx-batch-flip" => {
                            intents.push(ManagerUiIntent::OpenBatchDialog(
                                manager_protocol::BatchActionKind::Flip,
                                sel_paths,
                            ));
                        }
                        "ctx-batch-resize" => {
                            intents.push(ManagerUiIntent::OpenBatchDialog(
                                manager_protocol::BatchActionKind::Resize,
                                sel_paths,
                            ));
                        }
                        "ctx-batch-crop" => {
                            intents.push(ManagerUiIntent::OpenBatchDialog(
                                manager_protocol::BatchActionKind::Crop,
                                sel_paths,
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }

        // Quick Access / Tree Right-Click Menu
        if let Some((fav_path, pos)) = self.quick_context_menu.clone() {
            let fav_idx = state.favorites.iter().position(|p| p == &fav_path);
            let mut items = vec![PopupMenuEntry::Item(PopupMenuItem {
                id: "qa-open",
                label: "Open Folder",
                shortcut: "",
                icon: Some(Icon::FolderOpen),
                enabled: true,
                danger: false,
                active: false,
            })];
            if let Some(idx) = fav_idx {
                items.push(PopupMenuEntry::Separator);
                items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "qa-up",
                    label: "Move Up",
                    shortcut: "",
                    icon: Some(Icon::ArrowUp),
                    enabled: idx > 0,
                    danger: false,
                    active: false,
                }));
                items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "qa-down",
                    label: "Move Down",
                    shortcut: "",
                    icon: Some(Icon::ArrowDown),
                    enabled: idx + 1 < state.favorites.len(),
                    danger: false,
                    active: false,
                }));
                items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "qa-unpin",
                    label: "Unpin from Quick Access",
                    shortcut: "",
                    icon: Some(Icon::PinOff),
                    enabled: true,
                    danger: false,
                    active: false,
                }));
            } else {
                items.push(PopupMenuEntry::Item(PopupMenuItem {
                    id: "qa-pin",
                    label: "Pin to Quick Access",
                    shortcut: "",
                    icon: Some(Icon::Star),
                    enabled: true,
                    danger: false,
                    active: false,
                }));
            }
            let mut open = true;
            let clicked = popup_menu(&ctx, "manager_qa_ctx", pos, &items, &mut open);
            if !open {
                self.quick_context_menu = None;
            }
            if let Some(id) = clicked {
                self.quick_context_menu = None;
                match id.as_str() {
                    "qa-open" => {
                        intents.push(ManagerUiIntent::Domain(ManagerCommand::OpenFolder {
                            path: fav_path,
                        }))
                    }
                    "qa-up" => {
                        intents.push(ManagerUiIntent::Domain(ManagerCommand::MoveFavorite {
                            path: fav_path,
                            up: true,
                        }))
                    }
                    "qa-down" => {
                        intents.push(ManagerUiIntent::Domain(ManagerCommand::MoveFavorite {
                            path: fav_path,
                            up: false,
                        }))
                    }
                    "qa-unpin" => {
                        intents.push(ManagerUiIntent::Domain(ManagerCommand::RemoveFavorite {
                            path: fav_path,
                        }));
                    }
                    "qa-pin" => {
                        intents.push(ManagerUiIntent::Domain(ManagerCommand::AddFavorite {
                            path: fav_path,
                        }))
                    }
                    _ => {}
                }
            }
        }

        // Modal Dialogs (Native Lock Scrim, Settings, Rename, New Folder, Delete Confirm, Shortcuts)
        let sys_open = self.open_folder_dialog.is_open()
            || self.open_with_dialog.is_open()
            || self.copy_to_dialog.is_open()
            || self.move_to_dialog.is_open()
            || self.custom_startup_folder_dialog.is_open()
            || self.companion_app_dialog.is_open()
            || self.custom_font_dialog.is_open()
            || self.install_plugin_dialog.is_open()
            || self.batch_output_folder_dialog.is_open();
        if sys_open {
            render_modal_lock_scrim_with_rect(&ctx, "Waiting for OS file dialog...");
        } else {
            if self.batch_dialog.open {
                let bout = render_batch_dialog(&ctx, &mut self.batch_dialog);
                if let Some(rect) = bout.dialog_rect {
                    semantics.push(ViewportSemanticNode {
                        id: format!("batch-dialog-{:?}", self.batch_dialog.kind)
                            .to_ascii_lowercase(),
                        role: "dialog".to_owned(),
                        label: self.batch_dialog.kind.label().to_owned(),
                        rect: Some(rect),
                        enabled: true,
                        selected: false,
                        visible: true,
                        value: None,
                    });
                }
                if bout.pick_output_folder {
                    let start = (!self.batch_dialog.output_folder.trim().is_empty())
                        .then(|| PathBuf::from(self.batch_dialog.output_folder.trim()))
                        .or_else(|| state.current_folder.as_deref().map(PathBuf::from));
                    self.batch_output_folder_dialog.pick_folder(
                        &ctx,
                        "Select Batch Output Folder",
                        start,
                    );
                }
                if let Some(cmd) = bout.command {
                    self.dispatch_cmd(cmd);
                }
            }
            if self.plugin_action_dialog.open {
                let pout = render_plugin_action_dialog(&ctx, &mut self.plugin_action_dialog);
                if let Some(rect) = pout.dialog_rect {
                    semantics.push(ViewportSemanticNode {
                        id: "plugin-action-dialog".to_owned(),
                        role: "dialog".to_owned(),
                        label: self.plugin_action_dialog.title.clone(),
                        rect: Some(rect),
                        enabled: true,
                        selected: false,
                        visible: true,
                        value: None,
                    });
                }
                if let Some(sub) = pout.submission {
                    let repaint_ctx = ctx.clone();
                    let context = fw_protocol::plugin::PluginActionContext {
                        file_paths: sub.paths.iter().map(PathBuf::from).collect(),
                        selection_count: sub.paths.len(),
                        ..Default::default()
                    };
                    match self.plugin_bridge.invoke_action_with_params(
                        &sub.plugin_id,
                        sub.action_id,
                        sub.hook,
                        sub.params,
                        context,
                        Arc::new(move || repaint_ctx.request_repaint()),
                    ) {
                        Ok(_) => {
                            self.status_notice =
                                Some(format!("Running {}…", self.plugin_action_dialog.title));
                        }
                        Err(err) => {
                            self.status_notice = Some(format!("Plugin error: {err}"));
                        }
                    }
                }
            }
            if self.prefs.show_settings_dialog {
                let out = render_manager_settings_dialog(
                    &ctx,
                    &mut self.prefs,
                    &mut self.config,
                    &mut semantics,
                );
                if out.browse_custom_folder_requested {
                    let start = self
                        .config
                        .manager
                        .custom_startup_folder
                        .as_deref()
                        .or(state.current_folder.as_deref())
                        .map(PathBuf::from);
                    self.custom_startup_folder_dialog.pick_folder(
                        &ctx,
                        "Select Startup Folder",
                        start,
                    );
                }
                if out.config_changed {
                    self.apply_config_if_dirty(&ctx);
                }
                if out.io_mode_changed {
                    self.dispatch_cmd(ManagerCommand::SetIoMode {
                        mode: self.config.cache.io_mode,
                    });
                }
                if let Some(role) = out.browse_companion_role {
                    self.pending_companion_role = Some(role);
                    let title = match role {
                        ManagerCompanionRole::Viewer => "Choose Image Viewer Executable",
                        ManagerCompanionRole::Editor => "Choose Image Editor Executable",
                        ManagerCompanionRole::Manager => "Choose File Manager Executable",
                    };
                    let _ = self.companion_app_dialog.pick_executable(&ctx, title, None);
                }
                if out.browse_custom_font {
                    let _ = self.custom_font_dialog.pick_file(
                        &ctx,
                        "Choose UI Font File",
                        None,
                        vec![FileFilterSpec::new("Font Files", &["ttf", "otf", "ttc"])],
                    );
                }
                if out.browse_install_plugin {
                    let _ = self.install_plugin_dialog.pick_folder(
                        &ctx,
                        "Select Plugin Folder (containing plugin.json)",
                        None,
                    );
                }
            }

            if self.rename_modal_open {
                let mut open = self.rename_modal_open;
                let mut enter_confirm = false;
                let footer = DialogFooterSpec::custom(
                    Vec::new(),
                    vec![
                        DialogFooterButton::new(DialogAction::Ok, "Rename", ButtonVariant::Primary)
                            .with_icon(Some(Icon::Check)),
                        DialogFooterButton::new(
                            DialogAction::Cancel,
                            "Cancel",
                            ButtonVariant::Secondary,
                        ),
                    ],
                );
                let out = modal_dialog_with_footer(
                    &ctx,
                    "Rename Entry",
                    340.0,
                    &mut open,
                    &footer,
                    |ui| {
                        ui.label("New file or folder name:");
                        ui.add_space(4.0);
                        let r = ui
                            .add(TextEdit::singleline(&mut self.rename_input).desired_width(300.0));
                        if self.rename_focus_next {
                            r.request_focus();
                            self.rename_focus_next = false;
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    },
                );
                let act = out.as_ref().and_then(|o| o.action);
                if (enter_confirm || act == Some(DialogAction::Ok))
                    && !self.rename_input.trim().is_empty()
                {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::RenamePath {
                        path: self.rename_target_path.clone(),
                        new_name: self.rename_input.trim().to_owned(),
                    }));
                    self.rename_modal_open = false;
                } else if act == Some(DialogAction::Cancel) || !open {
                    self.rename_modal_open = false;
                }
            }

            if self.new_folder_modal_open {
                let mut open = self.new_folder_modal_open;
                let mut enter_create = false;
                let footer = DialogFooterSpec::custom(
                    Vec::new(),
                    vec![
                        DialogFooterButton::new(
                            DialogAction::Ok,
                            "Create Folder",
                            ButtonVariant::Primary,
                        )
                        .with_icon(Some(Icon::FolderPlus)),
                        DialogFooterButton::new(
                            DialogAction::Cancel,
                            "Cancel",
                            ButtonVariant::Secondary,
                        ),
                    ],
                );
                let out = modal_dialog_with_footer(
                    &ctx,
                    "Create New Folder",
                    340.0,
                    &mut open,
                    &footer,
                    |ui| {
                        ui.label("Folder name:");
                        ui.add_space(4.0);
                        let r = ui.add(
                            TextEdit::singleline(&mut self.new_folder_input).desired_width(300.0),
                        );
                        if self.new_folder_focus_next {
                            r.request_focus();
                            self.new_folder_focus_next = false;
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_create = true;
                        }
                    },
                );
                let act = out.as_ref().and_then(|o| o.action);
                if (enter_create || act == Some(DialogAction::Ok))
                    && !self.new_folder_input.trim().is_empty()
                    && let Some(parent) = &state.current_folder
                {
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::CreateFolder {
                        parent: parent.clone(),
                        name: self.new_folder_input.trim().to_owned(),
                    }));
                    self.new_folder_modal_open = false;
                } else if act == Some(DialogAction::Cancel) || !open {
                    self.new_folder_modal_open = false;
                }
            }

            if self.delete_confirm_open {
                let count = self.delete_confirm_paths.len();
                let body = if count == 1 {
                    format!(
                        "Permanently delete '{}' from disk? This cannot be undone.",
                        self.delete_confirm_paths[0]
                    )
                } else {
                    format!(
                        "Permanently delete {count} selected items from disk? This cannot be undone."
                    )
                };
                let mut open = self.delete_confirm_open;
                let confirmed = confirm_dialog(
                    &ctx,
                    "Delete Permanently",
                    &body,
                    "Delete Forever",
                    "Cancel",
                    &mut open,
                );
                self.delete_confirm_open = open;
                if confirmed == Some(true) {
                    let targets = std::mem::take(&mut self.delete_confirm_paths);
                    self.delete_confirm_open = false;
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::DeletePermanently {
                        paths: targets,
                    }));
                }
            }

            if self.shortcuts_modal_open {
                let mut open = self.shortcuts_modal_open;
                let out = modal_dialog_with_footer(
                    &ctx,
                    "Keyboard Shortcuts",
                    380.0,
                    &mut open,
                    &DialogFooterSpec::close_only("Close"),
                    |ui| {
                        for (k, desc) in [
                            ("Ctrl+O", "Open Folder"),
                            ("Ctrl+L", "Edit Path Bar"),
                            ("Ctrl+F", "Filter Bar (Substring / Regex)"),
                            ("Ctrl+G", "Locate Selected Item"),
                            ("Ctrl+H", "Toggle Hidden Files"),
                            ("F5", "Refresh Directory"),
                            ("F2", "Rename Selected Item"),
                            ("Ctrl+Shift+N", "Create New Folder"),
                            ("Del / Shift+Del", "Move to Trash / Delete Forever"),
                            ("Ctrl+C / Ctrl+V", "Copy / Paste Files"),
                            ("Enter", "Open Folder / View Image in Viewer"),
                            ("Backspace / Alt+Up", "Parent Folder"),
                            ("F11", "Toggle Fullscreen"),
                            ("Ctrl+,", "Open Settings"),
                        ] {
                            comp_egui_kit::key_value_row(ui, k, desc);
                        }
                    },
                );
                if out.as_ref().and_then(|o| o.action).is_some() {
                    open = false;
                }
                self.shortcuts_modal_open = open;
            }
        }

        // Ctrl + Scroll wheel adjusts Grid thumb size smoothly
        if !sys_open && !self.prefs.show_settings_dialog {
            let scroll_y = ctx.input(|i| {
                if i.modifiers.command {
                    i.smooth_scroll_delta.y
                } else {
                    0.0
                }
            });
            if scroll_y.abs() > 8.0 {
                let delta = if scroll_y > 0.0 { 1 } else { -1 };
                if let Some(next_sz) = step_thumb_size(to_scan_thumb_size(state.thumb_size), delta)
                {
                    let mapped = match next_sz {
                        ThumbSize::Xs => ManagerThumbSize::Xs,
                        ThumbSize::S => ManagerThumbSize::S,
                        ThumbSize::M => ManagerThumbSize::M,
                        ThumbSize::L => ManagerThumbSize::L,
                        ThumbSize::Xl => ManagerThumbSize::Xl,
                    };
                    intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                        size: mapped,
                    }));
                }
            }
            self.handle_shortcuts(&ctx, &state, &filtered, &mut intents);
        }

        self.poll_native_dialogs(ui, &ctx, &state);
        self.process_intents(&ctx, frame, &state, &filtered, intents);

        // Keep window geometry tracked cleanly for optional ui_state persistence
        let is_maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        self.last_window_maximized = is_maximized;
        if !is_maximized {
            let sz = content_rect.size();
            self.last_window_width = sz.x.round().clamp(480.0, 4096.0) as u16;
            self.last_window_height = sz.y.round().clamp(360.0, 4096.0) as u16;
        }

        let _ = visible_indices;
        self.last_nodes = semantics.nodes().to_vec();
        self.service_debug_waiters(&ctx, &state);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config_preserving_favorites();
        if self.config.manager.remember_ui_state {
            let state = self.state_rx.borrow().clone();
            let ui_st = self.prefs.to_persisted_ui_state(
                &state,
                &self.config,
                self.last_window_width,
                self.last_window_height,
                self.last_window_maximized,
            );
            let _ = save_manager_ui_state(&ui_st, &self.ui_state_file_path);
        }
        let _ = self.quit_tx.send(true);
    }
}

fn to_kit_launch_mode(mode: fw_protocol::CompanionAppMode) -> CompanionLaunchMode {
    match mode {
        fw_protocol::CompanionAppMode::PhotonBuiltIn => CompanionLaunchMode::BuiltInSibling,
        fw_protocol::CompanionAppMode::SystemDefault => CompanionLaunchMode::SystemDefault,
        fw_protocol::CompanionAppMode::Custom => CompanionLaunchMode::Custom,
    }
}

fn manager_profile_is_dev() -> bool {
    std::env::var("PHOTON_MANAGER_PROFILE")
        .map(|p| p.eq_ignore_ascii_case("dev"))
        .unwrap_or(false)
}

fn launch_manager_companion_viewer(
    spec: &fw_protocol::CompanionAppSpec,
    target: &Path,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let dev = manager_profile_is_dev();
    let candidates: [&str; 2] = if dev {
        ["photon-image-viewer-dev", "photon-image-viewer"]
    } else {
        ["photon-image-viewer", "photon-image-viewer-dev"]
    };
    launch_companion_app_with_activation(
        &CompanionAppLaunchSpec {
            role_label: "Image Viewer",
            mode: to_kit_launch_mode(spec.mode),
            custom_command: spec.custom_command.as_deref(),
            sibling_candidates: &candidates,
            sibling_profile_env: dev.then_some(("PHOTON_VIEWER_PROFILE", "dev")),
            sibling_file_prefix_arg: None,
            system_reveal_parent: false,
        },
        Some(target),
        activation_token,
    )
}

fn launch_manager_companion_editor(
    spec: &fw_protocol::CompanionAppSpec,
    target: &Path,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let dev = manager_profile_is_dev();
    let candidates: [&str; 2] = if dev {
        ["photon-image-editor-dev", "photon-image-editor"]
    } else {
        ["photon-image-editor", "photon-image-editor-dev"]
    };
    launch_companion_app_with_activation(
        &CompanionAppLaunchSpec {
            role_label: "Image Editor",
            mode: to_kit_launch_mode(spec.mode),
            custom_command: spec.custom_command.as_deref(),
            sibling_candidates: &candidates,
            sibling_profile_env: dev.then_some(("PHOTON_EDITOR_PROFILE", "dev")),
            sibling_file_prefix_arg: None,
            system_reveal_parent: false,
        },
        Some(target),
        activation_token,
    )
}

fn launch_manager_companion_manager(
    spec: &fw_protocol::CompanionAppSpec,
    target: &Path,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let dev = manager_profile_is_dev();
    let candidates: [&str; 2] = if dev {
        ["photon-image-manager-dev", "photon-image-manager"]
    } else {
        ["photon-image-manager", "photon-image-manager-dev"]
    };
    launch_companion_app_with_activation(
        &CompanionAppLaunchSpec {
            role_label: "File Manager",
            mode: to_kit_launch_mode(spec.mode),
            custom_command: spec.custom_command.as_deref(),
            sibling_candidates: &candidates,
            sibling_profile_env: dev.then_some(("PHOTON_MANAGER_PROFILE", "dev")),
            sibling_file_prefix_arg: Some("--reveal"),
            system_reveal_parent: true,
        },
        Some(target),
        activation_token,
    )
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("failed to create tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    let rt_handle = rt.handle().clone();

    let reveal_requested = cli.reveal.is_some();
    let raw_target = cli
        .reveal
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| cli.target.clone());
    let decoded_target = raw_target.as_deref().map(|raw| {
        decode_uri_or_path(raw)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| raw.to_owned())
    });

    let resolved_instance = if let Some(inst) = cli.instance.as_deref() {
        inst.to_owned()
    } else if !cli.new_window
        && matches!(
            try_forward_open_to_default_instance(
                &rt_handle,
                cli.profile.as_deref(),
                cli.sandbox_dir.clone(),
                decoded_target.as_deref(),
                reveal_requested,
            ),
            Ok(true)
        )
    {
        return ExitCode::SUCCESS;
    } else {
        let (_, def_paths) = match resolve_manager_identity(
            cli.profile.as_deref(),
            cli.sandbox_dir.clone(),
            Some("default"),
        ) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        };
        if !def_paths.socket_path.exists() {
            "default".to_owned()
        } else {
            format!("win-{}", std::process::id())
        }
    };

    let repaint_ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let repaint_slot_clone = repaint_ctx_slot.clone();
    let repaint_hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Ok(g) = repaint_slot_clone.lock()
            && let Some(ctx) = &*g
        {
            ctx.request_repaint();
        }
    });
    let (debug_router, debug_rx) = DebugRouter::with_gui_channel(32, Some(repaint_hook.clone()));

    let focus_seq = Arc::new(AtomicU64::new(0));
    let focus_seq_hook = focus_seq.clone();
    let pending_token: PendingActivationTokenSlot = Arc::new(Mutex::new(None));
    let token_hook = pending_token.clone();
    let ctx_focus_slot = repaint_ctx_slot.clone();
    let focus_hook: WindowFocusHook = Arc::new(move |token| {
        if let Some(tok) = token
            && !tok.trim().is_empty()
            && let Ok(mut g) = token_hook.lock()
        {
            *g = Some(tok);
        }
        focus_seq_hook.fetch_add(1, Ordering::Release);
        if let Ok(g) = ctx_focus_slot.lock()
            && let Some(ctx) = &*g
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    });

    let thumb_diag_slot: ThumbDiagnosticsSlot = Arc::new(Mutex::new(ThumbDiagnostics::default()));
    let host = match StartedManagerHost::start_on(
        &rt_handle,
        HostLaunchConfig {
            profile: cli.profile.clone(),
            sandbox_dir: cli.sandbox_dir.clone(),
            instance: resolved_instance.clone(),
            mode: "gui".to_owned(),
            config_path: cli.config.clone(),
            initial_target: decoded_target,
            initial_reveal: reveal_requested,
            with_stderr_log: !cli.quiet_stderr,
            io_mode_override: cli.io_mode.map(Into::into),
            thumb_diag: thumb_diag_slot.clone(),
            repaint_hook: Some(repaint_hook.clone()),
            focus_hook: Some(focus_hook),
        },
        debug_router,
    ) {
        Ok(h) => h,
        Err(err) => {
            eprintln!("failed to start manager host: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut quit_wake_rx = host.quit_rx.clone();
    let repaint_wake = repaint_hook.clone();
    rt_handle.spawn(async move {
        let _ = quit_wake_rx.changed().await;
        repaint_wake();
    });

    let cfg_path = resolve_manager_config_path(&host.paths, cli.config.as_deref());
    let mut manager_cfg = load_manager_config(&cfg_path);
    let ui_state_path = host.paths.ui_state_file();
    let saved_ui = if manager_cfg.manager.remember_ui_state {
        load_manager_ui_state(&ui_state_path)
    } else {
        None
    };
    let mut initial_prefs = ManagerUiPrefs::from_config(&manager_cfg);
    if let Some(ui_st) = &saved_ui {
        initial_prefs.apply_ui_state(ui_st);
        manager_cfg.manager.left_sidebar_width = ui_st.left_sidebar_width.clamp(170, 520);
        manager_cfg.manager.right_sidebar_width = ui_st.right_sidebar_width.clamp(210, 560);
        let restore_core = host.core.clone();
        let vm = ui_st.view_mode;
        let ts = ui_st.thumb_size;
        let sf = ui_st.sort_field;
        let so = ui_st.sort_order;
        rt_handle.block_on(async move {
            for cmd in [
                ManagerCommand::SetViewMode { mode: vm },
                ManagerCommand::SetThumbSize { size: ts },
                ManagerCommand::SetSortField { field: sf },
                ManagerCommand::SetSortOrder { order: so },
            ] {
                let env = Envelope::new("restore-ui-state", ClientKind::Gui, cmd);
                let _ = restore_core.dispatch(env).await;
            }
        });
    }
    let thumb_cache_dir = resolve_thumb_cache_dir(&host.paths);
    let disk_budget = u64::from(manager_cfg.cache.thumb_disk_budget_mib) * 1024 * 1024;
    let ram_budget = (manager_cfg.cache.thumb_ram_budget_mib as usize) * 1024 * 1024;
    let gpu_budget = (manager_cfg.cache.thumb_gpu_budget_mib as usize) * 1024 * 1024;
    let thumb_coord = ManagerThumbnailCoordinator::new(
        rt_handle.clone(),
        ThumbnailDiskCache::new(thumb_cache_dir, disk_budget),
        ram_budget,
        usize::from(manager_cfg.cache.worker_threads),
    );
    let thumb_pool = ThumbnailTexturePool::new(gpu_budget);

    let min_win_w = manager_cfg.manager.min_width_pt.max(480);
    let min_win_h = manager_cfg.manager.min_height_pt.max(360);
    let init_win_w = saved_ui
        .as_ref()
        .map_or(manager_cfg.manager.window_width, |s| s.window_width)
        .clamp(min_win_w, 4096);
    let init_win_h = saved_ui
        .as_ref()
        .map_or(manager_cfg.manager.window_height, |s| s.window_height)
        .clamp(min_win_h, 4096);
    let init_w = f32::from(init_win_w);
    let init_h = f32::from(init_win_h);
    let init_maximized = match manager_cfg.manager.startup_sizing {
        manager_protocol::StartupWindowMode::LastState => {
            saved_ui.as_ref().is_some_and(|s| s.window_maximized)
        }
        manager_protocol::StartupWindowMode::Maximize => true,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!(
                "{} [{}]",
                host.identity.display_name, resolved_instance
            ))
            .with_app_id(host.identity.app_id.clone())
            .with_min_inner_size([f32::from(min_win_w), f32::from(min_win_h)])
            .with_inner_size([init_w, init_h])
            .with_maximized(init_maximized),
        multisampling: if manager_cfg.appearance.anti_aliasing
            == manager_protocol::ConfigAntiAliasingMode::HighQuality
        {
            4
        } else {
            0
        },
        renderer: eframe::Renderer::Glow,
        glow_options: eframe::egui_glow::GlowConfiguration {
            hardware_acceleration: if manager_cfg.appearance.hardware_acceleration {
                eframe::egui_glow::HardwareAcceleration::Preferred
            } else {
                eframe::egui_glow::HardwareAcceleration::Off
            },
            ..Default::default()
        },
        ..Default::default()
    };

    let app_core = host.core.clone();
    let app_state_rx = app_core.subscribe_state();
    let app_quit_rx = host.quit_rx.clone();
    let app_quit_tx = host.quit_tx.clone();
    let app_milestones = host.milestones.clone();
    let app_paths = host.paths.clone();
    let dpi_ctl = DpiController::detect_host();

    let gui_res = eframe::run_native(
        "Photon Manager",
        options,
        Box::new(move |cc| {
            if let Ok(mut g) = repaint_ctx_slot.lock() {
                *g = Some(cc.egui_ctx.clone());
            }
            let mut font_mgr = FontManager::new(false);
            let active_font = font_mgr.sync_policy(
                &cc.egui_ctx,
                dpi_ctl.probe().desktop,
                &FontSourcePolicy::BuiltinNotoOnly,
            );
            let mut theme_ctl = ThemeController::new();
            theme_ctl.sync(
                &cc.egui_ctx,
                initial_prefs.theme_mode,
                1.0,
                &active_font.egui_family,
            );

            Ok(Box::new(ManagerEguiApp {
                rt_handle,
                core: app_core,
                state_rx: app_state_rx,
                quit_rx: app_quit_rx,
                quit_tx: app_quit_tx,
                debug_rx,
                milestones: app_milestones,
                paths: app_paths,
                config_file_path: cfg_path,
                ui_state_file_path: ui_state_path,
                config: manager_cfg,
                prefs: initial_prefs,
                dpi_ctl,
                font_mgr,
                active_font,
                theme_ctl,
                thumb_coord,
                thumb_pool,
                thumb_diag_slot,
                open_folder_dialog: PendingDialog::new(),
                open_with_dialog: PendingDialog::new(),
                copy_to_dialog: PendingDialog::new(),
                move_to_dialog: PendingDialog::new(),
                custom_startup_folder_dialog: PendingDialog::new(),
                companion_app_dialog: PendingDialog::new(),
                custom_font_dialog: PendingDialog::new(),
                install_plugin_dialog: PendingDialog::new(),
                pending_companion_role: None,
                pending_copy_paths: None,
                pending_move_paths: None,
                clipboard: ClipboardService::new(),
                copied_files_clipboard: Vec::new(),
                expanded_folders: BTreeSet::new(),
                folder_children: HashMap::new(),
                last_listing_epoch: 0,
                last_reveal_seq: 0,
                pending_reveal_path: None,
                last_root_folder: None,
                last_show_hidden: false,
                last_window_width: init_win_w,
                last_window_height: init_win_h,
                last_window_maximized: init_maximized,
                path_editing: false,
                folder_input: String::new(),
                request_path_focus: false,
                filter_bar_open: false,
                filter_query: String::new(),
                filter_case_sensitive: false,
                filter_regex: false,
                request_filter_focus: false,
                quick_access_editing: false,
                selection_anchor: None,
                toolbar_overflow_open: false,
                active_menu: None,
                last_sort_anchor: None,
                entry_context_menu: None,
                quick_context_menu: None,
                rename_modal_open: false,
                rename_target_path: String::new(),
                rename_input: String::new(),
                rename_focus_next: false,
                new_folder_modal_open: false,
                new_folder_input: String::new(),
                new_folder_focus_next: false,
                delete_confirm_open: false,
                delete_confirm_paths: Vec::new(),
                batch_dialog: BatchDialogState::default(),
                plugin_action_dialog: PluginActionDialogState::default(),
                batch_output_folder_dialog: PendingDialog::new(),
                last_seen_batch_job_id: 0,
                shortcuts_modal_open: false,
                status_notice: None,
                last_nodes: Vec::new(),
                injected_events: Vec::new(),
                pending_screenshots: VecDeque::new(),
                pending_ui_trees: Vec::new(),
                pending_actions: Vec::new(),
                window_ctl: WindowCommandController::new(),
                pending_window_cmd: None,
                frame_id: 0,
                first_frame_logged: false,
                is_fullscreen: false,
                last_ppp: 1.0,
                focus_seq,
                handled_focus_seq: 0,
                pending_activation_token: pending_token,
                focus_helper: WindowFocusHelper::new(),
                plugin_bridge: fw_shell::plugin::AppPluginBridge::new(
                    fw_protocol::plugin::PluginTargetApp::Manager,
                    fw_storage::Profile::resolve(None, None, "PHOTON_MANAGER")
                        .ok()
                        .and_then(|p| matches!(p, fw_storage::Profile::Dev).then_some("dev"))
                        .map(str::to_owned),
                    vec![
                        fw_protocol::plugin::CAP_FILE_PATH.to_owned(),
                        fw_protocol::plugin::CAP_SELECTION_PATHS.to_owned(),
                        fw_protocol::plugin::CAP_PROGRESS_CANCEL.to_owned(),
                        fw_protocol::plugin::CAP_OPEN_OUTPUT.to_owned(),
                        fw_protocol::plugin::CAP_INSPECTOR_KV.to_owned(),
                        fw_protocol::plugin::CAP_UI_SIDEBAR_PANEL.to_owned(),
                        fw_protocol::plugin::CAP_UI_QUICK_ACTION.to_owned(),
                        fw_protocol::plugin::CAP_UI_CONTEXT_MENU.to_owned(),
                        fw_protocol::plugin::CAP_UI_OPTIONS_MENU.to_owned(),
                    ],
                ),
                close_sent: false,
            }))
        }),
    );

    rt.block_on(host.shutdown());
    match gui_res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("manager GUI exited with error: {err}");
            ExitCode::FAILURE
        }
    }
}
