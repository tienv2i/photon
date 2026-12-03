//! Desktop GUI runner (`photon-image-viewer`) built directly on `eframe` 0.37 (`glow`),
//! composing:
//! - L1 (`fw-*` via `viewer-host` / `viewer-core`)
//! - L2 Shared Components (`comp-egui-kit`, `comp-egui-viewport`, `comp-image`)
//! - L3 App-local Components (`src/components/*`, `thumbnail_coordinator`, `thumbnail_textures`)

mod components;
mod thumbnail_coordinator;
mod ui_prefs;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use comp_egui_kit::{
    ActiveFontInfo, ClipboardService, CompanionAppLaunchSpec, CompanionLaunchMode, DesignTokens,
    DpiController, FileFilterSpec, FloatingPanelPlacement, FontManager, Icon, OwnedPopupMenuEntry,
    OwnedPopupMenuItem, PendingActivationTokenSlot, PendingDialog, PopupMenuEntry, PopupMenuItem,
    PopupMenuOptions, SegmentOption, SidebarDockState, SidebarDockStyle, SidebarPanelOutcome,
    SidebarPanelSpec, SidebarSide, ThemeController, ThemeMode, WindowFocusHelper, confirm_dialog,
    copy_file_to_dir, delete_file_permanently, floating_panel,
    launch_companion_app_with_activation, move_file_to_dir, move_to_trash,
    owned_popup_menu_with_options, poll_file_drop, popup_menu_with_options,
    render_modal_lock_scrim_with_rect, sidebar_container_side_styled, sidebar_panel,
    sidebar_splitter_styled,
};
use comp_egui_viewport::{
    GenerationTextureCache, SemanticCollector, StartupWindowFitInput, ThumbnailTexturePool,
    TiledViewportPool, ViewportSemanticNode, WindowCommandController, WindowCommandOutcome,
    WindowCommandSpec, WindowControlKind, WindowResizeSpec, WindowResizeUnit,
    compute_startup_window_fit, compute_top_bottom_bar_overlap, request_viewport_screenshot,
    rotation_deg_to_quarters,
};
use comp_image::{
    ColorAdjustLut, ColorAdjustParams, encode_png_rgba8, probe_oriented_dimensions, transform_rgba8,
};
use comp_open::{VirtualEntryRef, decode_uri_or_path, viewer_dialog_filter_groups};
use components::{
    ViewerUiIntent,
    canvas_stage::{
        ActivePluginRegionTool, CanvasStageCtx, ManhwaScrollMetrics, ReaderTextureCache,
        render_canvas_stage,
    },
    color_panel::render_color_body,
    export_dialog::{self, ExportDialogDraft, ExportMode, render_export_dialog},
    filmstrip::{
        FilmstripRenderCtx, FilmstripViewState, filmstrip_overlay_rect_with_top,
        render_filmstrip_panel,
    },
    inspector_panel::{InspectorPanelCtx, render_info_body, render_inspector_body},
    plugin_panel::{
        PluginOptionsPopoverCtx, ViewerPluginPanelDesc, active_job_stage_label,
        build_viewer_plugin_context_menu_sections, collect_plugin_context_menus,
        collect_plugin_options_menus, collect_sidebar_plugin_panels, find_plugin_shortcut_intent,
        options_item_to_intent, render_plugin_options_popover, render_plugin_panel_contents,
        resolve_active_region_tool, trigger_to_intent,
    },
    quick_edit_panel::{
        CropDragMode, QuickEditDraft, QuickEditPanelCtx, QuickEditTab, apply_crop_canvas_drag,
        hit_test_crop_handle, paint_crop_overlay, render_quick_edit_panel,
    },
    region_mapper::SourceRegion,
    region_overlay::{hit_test_region_id, layout_overlay, paint_overlay},
    region_tool::RegionSelection,
    settings_dialog::{
        ViewerCompanionRole, apply_picked_companion_command_to_draft,
        apply_picked_custom_font_to_draft, apply_picked_global_python_bin,
        apply_picked_plugin_install, render_settings_dialog,
    },
    status_bar::render_status_bar,
    top_bar::{
        ToolbarMetrics, ToolbarZoneLayout, collect_plugin_toolbar_items, compute_toolbar_zone,
        hud_pointer_near_anchor, render_top_bar,
    },
};
use egui::{Key, PointerButton};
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
use fw_storage::{AppPaths, Journal, now_ms, sanitize_instance_id, write_bytes_atomically};
use thumbnail_coordinator::ThumbnailCoordinator;
use tokio::sync::{oneshot, watch};
use ui_prefs::ViewerUiPrefs;
use viewer_core::io_admission::VolumeIoGate;
use viewer_core::{
    ActiveDecodedFrame, FilmstripDiagnosticsSlot, GpuMaxTextureSideSlot, SharedReaderHub,
    ViewerCore, ViewportDiagnosticsSlot, WindowFocusHook,
};
use viewer_host::{
    GuiLaunchDecision, GuiLaunchPolicyRequest, HostLaunchConfig, StartedViewerHost,
    resolve_gui_launch_decision,
};
use viewer_protocol::{
    FilmstripDiagnostics, HudVisibility, IoModeSetting, LoadStatus, ManhwaFitMode, StartupOpenMode,
    StartupWindowFitMode, ToolbarPlacement, ViewerCommand, ViewerConfig, ViewerExportFormat,
    ViewerState, ViewerViewMode, ViewportDiagnostics,
};

const MAX_SCREENSHOT_ARTIFACT_BYTES: usize = 32 * 1024 * 1024;
const SCREENSHOT_WAIT_THUMBS_TAG: &str = "root+filmstrip";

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
    name = "photon-image-viewer",
    version,
    about = "Fast standalone Image Viewer GUI on egui/eframe (framework stage)"
)]
struct Cli {
    #[arg(long)]
    profile: Option<String>,

    #[arg(long)]
    sandbox_dir: Option<PathBuf>,

    /// Explicit instance identifier (`default`, `demo`, ...); omit to use `config.window.instance_mode`.
    #[arg(long)]
    instance: Option<String>,

    #[arg(long)]
    config: Option<PathBuf>,

    #[arg(long)]
    max_dimension: Option<u32>,

    #[arg(long, value_enum)]
    io_mode: Option<CliIoMode>,

    #[arg(long)]
    quiet_stderr: bool,

    /// Always open a fresh independent window instead of reusing a running window.
    #[arg(long, conflicts_with = "reuse_window")]
    new_window: bool,

    /// Reuse an existing `"default"` window via IPC handoff instead of opening a second window.
    #[arg(long, alias = "single-window")]
    reuse_window: bool,

    /// Optional initial image files, folders, or `file://` URIs to open.
    files: Vec<String>,
}

struct PendingScreenshot {
    request: ScreenshotRequest,
    enqueued_at: Instant,
    deadline: Instant,
    reply: oneshot::Sender<Result<ScreenshotArtifact, ProtocolError>>,
}

enum PendingConfirmOp {
    MoveToTrash(PathBuf),
    DeletePermanent(PathBuf),
    OverwriteCopy { src: PathBuf, dest_dir: PathBuf },
    OverwriteMove { src: PathBuf, dest_dir: PathBuf },
}

/// Scroll-direction-aware ("headroom") visibility state for Manhwa vertical strip chrome.
/// Scrolling down past a threshold hides the bars; scrolling up reveals them immediately.
#[derive(Clone, Copy, Debug)]
struct ManhwaChromeHeadroom {
    last_scroll_y: Option<f32>,
    scroll_accum: f32,
    revealed_by_scroll: bool,
    last_epoch: u64,
}

impl Default for ManhwaChromeHeadroom {
    fn default() -> Self {
        Self {
            last_scroll_y: None,
            scroll_accum: 0.0,
            revealed_by_scroll: true,
            last_epoch: 0,
        }
    }
}

impl ManhwaChromeHeadroom {
    const TOP_PIN_PT: f32 = 16.0;
    const HIDE_DOWN_PT: f32 = 20.0;
    const SHOW_UP_PT: f32 = 14.0;
    const DEADZONE_PT: f32 = 0.5;
    const BOTTOM_BOUNCE_MARGIN_PT: f32 = 2.0;

    fn reset(&mut self) {
        self.last_scroll_y = None;
        self.scroll_accum = 0.0;
        self.revealed_by_scroll = true;
    }

    fn update(&mut self, epoch: u64, metrics: ManhwaScrollMetrics) -> bool {
        if self.last_epoch != epoch {
            self.last_epoch = epoch;
            self.reset();
        }
        if metrics.programmatic_jump {
            self.last_scroll_y = Some(metrics.scroll_y);
            self.scroll_accum = 0.0;
            if metrics.scroll_y <= Self::TOP_PIN_PT {
                self.revealed_by_scroll = true;
            }
            return self.revealed_by_scroll;
        }
        if metrics.scroll_y <= Self::TOP_PIN_PT || metrics.max_scroll_y <= Self::TOP_PIN_PT {
            self.last_scroll_y = Some(metrics.scroll_y);
            self.scroll_accum = 0.0;
            self.revealed_by_scroll = true;
            return true;
        }
        let Some(prev_y) = self.last_scroll_y else {
            self.last_scroll_y = Some(metrics.scroll_y);
            return self.revealed_by_scroll;
        };
        self.last_scroll_y = Some(metrics.scroll_y);
        let dy = metrics.scroll_y - prev_y;
        if dy.abs() < Self::DEADZONE_PT {
            return self.revealed_by_scroll;
        }
        // Ignore upward rubber-band bounce at/past the bottom edge of the strip.
        if dy < 0.0 && metrics.scroll_y >= (metrics.max_scroll_y - Self::BOTTOM_BOUNCE_MARGIN_PT) {
            self.scroll_accum = 0.0;
            return self.revealed_by_scroll;
        }
        if (dy > 0.0 && self.scroll_accum < 0.0) || (dy < 0.0 && self.scroll_accum > 0.0) {
            self.scroll_accum = 0.0;
        }
        self.scroll_accum += dy;
        if self.scroll_accum >= Self::HIDE_DOWN_PT {
            self.revealed_by_scroll = false;
            self.scroll_accum = 0.0;
        } else if self.scroll_accum <= -Self::SHOW_UP_PT {
            self.revealed_by_scroll = true;
            self.scroll_accum = 0.0;
        }
        self.revealed_by_scroll
    }
}

struct ViewerEguiApp {
    rt_handle: tokio::runtime::Handle,
    core: CoreHandle<ViewerCore>,
    io_gate: Arc<VolumeIoGate>,
    journal: Arc<Journal>,
    state_rx: watch::Receiver<Arc<ViewerState>>,
    frame_rx: watch::Receiver<Option<ActiveDecodedFrame>>,
    reader_hub: SharedReaderHub,
    quit_rx: watch::Receiver<bool>,
    quit_tx: watch::Sender<bool>,
    debug_rx: GuiDebugReceiver,
    milestones: MilestoneTracker,
    paths: AppPaths,
    config_file_path: PathBuf,
    config: ViewerConfig,
    prefs: ViewerUiPrefs,
    dpi_ctl: DpiController,
    font_mgr: FontManager,
    active_font: ActiveFontInfo,
    theme_ctl: ThemeController,
    open_dialog: PendingDialog<Vec<PathBuf>>,
    open_folder_dialog: PendingDialog<Option<PathBuf>>,
    open_with_dialog: PendingDialog<Result<(), String>>,
    copy_to_dialog: PendingDialog<Option<PathBuf>>,
    move_to_dialog: PendingDialog<Option<PathBuf>>,
    companion_app_dialog: PendingDialog<Option<PathBuf>>,
    custom_font_dialog: PendingDialog<Option<PathBuf>>,
    install_plugin_dialog: PendingDialog<Option<PathBuf>>,
    python_bin_dialog: PendingDialog<Option<PathBuf>>,
    pending_companion_role: Option<ViewerCompanionRole>,
    pending_copy_src: Option<PathBuf>,
    pending_move_src: Option<PathBuf>,
    pending_confirm: Option<PendingConfirmOp>,
    confirm_open: bool,
    clipboard: ClipboardService,
    toolbar_overflow_open: bool,
    reader_options_open: bool,
    reader_options_anchor: egui::Pos2,
    reader_options_btn_rect: Option<egui::Rect>,
    workspace_menu_open: bool,
    workspace_menu_anchor: egui::Pos2,
    workspace_btn_rect: Option<egui::Rect>,
    canvas_context_menu_open: bool,
    canvas_context_anchor: egui::Pos2,
    context_target_path: Option<PathBuf>,
    context_target_item_id: Option<u64>,
    manhwa_scroll_to_idx: Option<usize>,
    status_notice: Option<(String, Instant)>,
    show_color_panel: bool,
    color_options_open: bool,
    color_options_anchor: egui::Pos2,
    color_options_btn_rect: Option<egui::Rect>,
    color_params: ColorAdjustParams,
    color_revision: u64,
    last_color_content_gen: u64,
    sidebar_dock: SidebarDockState,
    tex_cache: GenerationTextureCache,
    reader_tex_cache: ReaderTextureCache,
    tiled_pool: TiledViewportPool,
    thumb_coord: ThumbnailCoordinator,
    thumb_textures: ThumbnailTexturePool,
    filmstrip_view: FilmstripViewState,
    filmstrip_diag_slot: FilmstripDiagnosticsSlot,
    viewport_diag_slot: ViewportDiagnosticsSlot,
    gpu_max_texture_side_slot: GpuMaxTextureSideSlot,
    semantics: SemanticCollector,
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
    rendered_revision: u64,
    rendered_generation: u64,
    last_pending_more_tiles: bool,
    last_window_size: [u32; 2],
    last_normal_window_size_pt: [u32; 2],
    last_window_maximized: bool,
    last_content_size_pt: Option<[f32; 2]>,
    last_resize_at: Option<Instant>,
    last_ppp: f32,
    last_effective_pixel_scale: f32,
    last_top_bar_visible: bool,
    last_bottom_bar_visible: bool,
    hud_reveal_until: Option<Instant>,
    manhwa_headroom: ManhwaChromeHeadroom,
    is_fullscreen: bool,
    focus_seq: Arc<AtomicU64>,
    handled_focus_seq: u64,
    pending_activation_token: PendingActivationTokenSlot,
    focus_helper: WindowFocusHelper,
    last_monitor_saved: bool,
    startup_fit_attempts: u8,
    startup_fit_done: bool,
    close_sent: bool,
    /// Open declarative plugin sidebar panel IDs (`"plugin:<plugin_id>:<panel_id>"`).
    open_plugin_panels: Vec<String>,
    /// Active secondary popover state for one declarative plugin panel (`(unique_id, anchor, trigger_rect)`).
    plugin_panel_options_open: Option<(String, egui::Pos2, egui::Rect)>,
    /// Deferred shortcut waiting for first lazy plugin discovery to finish.
    pending_plugin_shortcut: Option<String>,
    /// Last committed region selection `(panel_unique_id, selection)` used by retry actions.
    last_plugin_region: Option<(String, RegionSelection)>,
    last_overlay_toolbar_rect: Option<egui::Rect>,
    /// Quick Edit sidebar visibility (session state, opened from View → Quick Edit).
    show_quick_edit_panel: bool,
    /// Staged (unapplied) Quick Edit draft; `Apply` turns it into `ApplyEdits`.
    quick_edit_draft: QuickEditDraft,
    crop_drag_session: Option<(CropDragMode, egui::Rect)>,
    /// Export / Print modal draft.
    export_draft: ExportDialogDraft,
    /// `true` while the Export / Print modal is showing.
    export_dialog_open: bool,
    /// Native Save-As picker for the export destination.
    export_path_dialog: PendingDialog<Option<PathBuf>>,
    /// `true` when a print-destination discovery was already requested this session.
    print_destinations_requested: bool,
    /// CUPS availability probe (`lp`/`lpstat`), resolved lazily on first use.
    cups_available: bool,
    /// Committed Quick Edit preview texture (rebuilt per `ViewerEditState::revision`).
    quick_edit_preview: components::quick_edit_preview::QuickEditPreviewCache,
    /// Window title without the `[W × H]` debug suffix.
    base_title: String,
    /// Last `[W × H]` suffix pushed to the OS title bar (debug builds only).
    last_title_size: Option<[u32; 2]>,
}

impl ViewerEguiApp {
    /// Debug-builds only: mirror the live window size into the OS title bar so layout work can be
    /// measured on a real WM. Release builds never touch the title, so it stays stable/clean.
    fn sync_debug_title(&mut self, ctx: &egui::Context) {
        if !cfg!(debug_assertions) {
            return;
        }
        let size = self.last_window_size;
        if self.last_title_size == Some(size) {
            return;
        }
        self.last_title_size = Some(size);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{}  [{} × {}]",
            self.base_title, size[0], size[1]
        )));
    }

    fn submit_command(&self, cmd: ViewerCommand) {
        let core = self.core.clone();
        let journal = self.journal.clone();
        let id = format!("gui-{}-{}", now_ms(), self.frame_id);
        let env = Envelope::new(id, ClientKind::Gui, cmd);
        self.rt_handle.spawn(async move {
            if let Ok(resp) = core.dispatch(env.clone()).await {
                let _ = journal.record_dispatch(&env, &resp);
            }
        });
    }

    fn set_filmstrip_visible(&mut self, ctx: &egui::Context, visible: bool) {
        self.prefs.show_filmstrip = visible;
        let changed = self.thumb_coord.set_visible(visible);
        if !visible {
            // Reclaim GPU thumbnail textures immediately while preserving bounded RAM LRU cache
            self.thumb_textures.clear();
            self.filmstrip_view.last_viewport_range = [0, 0];
            self.filmstrip_view.last_overscan_range = [0, 0];
            self.filmstrip_view.last_ready_visible_count = 0;
            self.filmstrip_view.last_visible_paths.clear();
        }
        if changed {
            ctx.request_repaint();
        }
    }

    fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
    }

    fn current_active_path(&self) -> Option<PathBuf> {
        self.state_rx
            .borrow()
            .current_path
            .as_deref()
            .and_then(|p| decode_uri_or_path(p).or_else(|| Some(PathBuf::from(p))))
    }

    fn context_or_active_path(&self) -> Option<PathBuf> {
        self.context_target_path
            .clone()
            .or_else(|| self.current_active_path())
    }

    fn resolve_backing_fs_path(path: &Path) -> PathBuf {
        VirtualEntryRef::parse(path)
            .map(|vr| vr.container_path().to_path_buf())
            .unwrap_or_else(|| path.to_path_buf())
    }

    fn apply_intents(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        intents: Vec<ViewerUiIntent>,
    ) {
        for intent in intents {
            match intent {
                ViewerUiIntent::OpenDialogRequested => {
                    let start_dir = self
                        .current_active_path()
                        .map(|p| Self::resolve_backing_fs_path(&p))
                        .and_then(|p| p.parent().map(Path::to_path_buf));
                    let filters = viewer_dialog_filter_groups()
                        .into_iter()
                        .map(|(label, exts)| FileFilterSpec::new(label, &exts))
                        .collect();
                    let _ = self
                        .open_dialog
                        .open_files(ctx, "Open Images", start_dir, filters);
                }
                ViewerUiIntent::OpenFolderDialogRequested => {
                    let start_dir = self
                        .current_active_path()
                        .map(|p| Self::resolve_backing_fs_path(&p))
                        .and_then(|p| p.parent().map(Path::to_path_buf));
                    let _ =
                        self.open_folder_dialog
                            .pick_folder(ctx, "Open Image Folder", start_dir);
                }
                ViewerUiIntent::RefreshRequested => {
                    let st_snap = self.state_rx.borrow().clone();
                    self.tex_cache.clear();
                    self.reader_tex_cache.clear();
                    self.tiled_pool.clear();
                    self.thumb_coord.clear_ram_cache();
                    self.thumb_textures.clear();
                    if let Some(cur) = st_snap.current_path.clone() {
                        self.submit_command(ViewerCommand::Open { path: cur });
                        self.set_notice("Refreshed");
                    } else if !st_snap.playlist.is_empty() {
                        self.submit_command(ViewerCommand::OpenFiles {
                            paths: st_snap.playlist.clone(),
                        });
                        self.set_notice("Refreshed");
                    }
                }
                ViewerUiIntent::OpenWithDialogRequested => {
                    if let Some(p) = self.context_or_active_path() {
                        let fs_path = Self::resolve_backing_fs_path(&p);
                        let _ = self.open_with_dialog.open_with(ctx, fs_path);
                    }
                }
                ViewerUiIntent::CopyImageContentRequested => {
                    let st_snap = self.state_rx.borrow().clone();
                    let rot_q = if st_snap.view_mode == ViewerViewMode::Vertical {
                        0
                    } else {
                        rotation_deg_to_quarters(st_snap.rotation_deg)
                    };
                    let hub_frame = self
                        .context_target_item_id
                        .and_then(|tid| self.reader_hub.get_frame(st_snap.collection_epoch, tid));
                    let primary_frame = self.frame_rx.borrow().clone();
                    let chosen: Option<&ActiveDecodedFrame> =
                        hub_frame.as_deref().or(primary_frame.as_ref());
                    if let Some(frame_data) = chosen {
                        let (src_w, src_h, src_rgba): (u32, u32, &[u8]) = if let Some(full) =
                            frame_data.image.pyramid.as_deref().and_then(|v| v.first())
                        {
                            (full.width.max(1), full.height.max(1), &full.rgba8)
                        } else {
                            (
                                frame_data.image.overview_width.max(1),
                                frame_data.image.overview_height.max(1),
                                &frame_data.image.rgba8,
                            )
                        };
                        let (dims, mut pixels) = if rot_q == 0 && !st_snap.flip_h && !st_snap.flip_v
                        {
                            ([src_w, src_h], src_rgba.to_vec())
                        } else {
                            transform_rgba8(
                                src_w,
                                src_h,
                                src_rgba,
                                st_snap.flip_h,
                                st_snap.flip_v,
                                rot_q,
                            )
                        };
                        if !self.color_params.is_identity() {
                            ColorAdjustLut::from_params(&self.color_params)
                                .apply_rgba8_in_place(&mut pixels);
                        }
                        match self.clipboard.copy_rgba_image(dims[0], dims[1], &pixels) {
                            Ok(()) => self.set_notice("Copied image content to clipboard"),
                            Err(e) => self.set_notice(format!("Copy image failed: {e}")),
                        }
                    } else {
                        self.set_notice("No decoded image available to copy");
                    }
                }
                ViewerUiIntent::CopyPathRequested => {
                    if let Some(p) = self.context_or_active_path() {
                        let fs_path = Self::resolve_backing_fs_path(&p);
                        let s = fs_path.to_string_lossy().into_owned();
                        match self.clipboard.copy_text(ctx, &s) {
                            Ok(()) => self.set_notice("Copied path to clipboard"),
                            Err(e) => self.set_notice(format!("Copy path failed: {e}")),
                        }
                    }
                }
                ViewerUiIntent::CopyToRequested => {
                    if let Some(p) = self.context_or_active_path() {
                        if VirtualEntryRef::is_virtual(&p) {
                            self.set_notice("Copy To is disabled inside archive/PDF pages");
                        } else {
                            let start_dir = p.parent().map(Path::to_path_buf);
                            self.pending_copy_src = Some(p);
                            let _ = self.copy_to_dialog.pick_folder(
                                ctx,
                                "Copy Image To Folder...",
                                start_dir,
                            );
                        }
                    }
                }
                ViewerUiIntent::MoveToRequested => {
                    if let Some(p) = self.context_or_active_path() {
                        if VirtualEntryRef::is_virtual(&p) {
                            self.set_notice("Move To is disabled inside archive/PDF pages");
                        } else {
                            let start_dir = p.parent().map(Path::to_path_buf);
                            self.pending_move_src = Some(p);
                            let _ = self.move_to_dialog.pick_folder(
                                ctx,
                                "Move Image To Folder...",
                                start_dir,
                            );
                        }
                    }
                }
                ViewerUiIntent::MoveToTrashRequested => {
                    if let Some(p) = self.context_or_active_path() {
                        if VirtualEntryRef::is_virtual(&p) {
                            self.set_notice("Cannot Trash individual page inside archive/PDF");
                        } else {
                            self.pending_confirm = Some(PendingConfirmOp::MoveToTrash(p));
                            self.confirm_open = true;
                        }
                    }
                }
                ViewerUiIntent::DeletePermanentRequested => {
                    if let Some(p) = self.context_or_active_path() {
                        if VirtualEntryRef::is_virtual(&p) {
                            self.set_notice("Cannot Delete individual page inside archive/PDF");
                        } else {
                            self.pending_confirm = Some(PendingConfirmOp::DeletePermanent(p));
                            self.confirm_open = true;
                        }
                    }
                }
                ViewerUiIntent::ContextMenuRequested {
                    pos,
                    target_path,
                    target_item_id,
                } => {
                    self.toolbar_overflow_open = false;
                    self.reader_options_open = false;
                    self.workspace_menu_open = false;
                    self.canvas_context_anchor = pos;
                    self.context_target_path = target_path
                        .as_deref()
                        .and_then(|p| decode_uri_or_path(p).or_else(|| Some(PathBuf::from(p))));
                    self.context_target_item_id = target_item_id;
                    self.canvas_context_menu_open = true;
                }
                ViewerUiIntent::ReaderOptionsClicked {
                    anchor,
                    button_rect,
                } => {
                    self.toolbar_overflow_open = false;
                    self.workspace_menu_open = false;
                    self.canvas_context_menu_open = false;
                    self.reader_options_anchor = anchor;
                    self.reader_options_btn_rect = Some(button_rect);
                    self.reader_options_open = !self.reader_options_open;
                }
                ViewerUiIntent::WorkspaceMenuClicked {
                    anchor,
                    button_rect,
                } => {
                    self.toolbar_overflow_open = false;
                    self.reader_options_open = false;
                    self.canvas_context_menu_open = false;
                    self.workspace_menu_anchor = anchor;
                    self.workspace_btn_rect = Some(button_rect);
                    self.workspace_menu_open = !self.workspace_menu_open;
                }
                ViewerUiIntent::ManhwaVisibleIndexChanged(index) => {
                    if self.state_rx.borrow().current_index != Some(index) {
                        self.submit_command(ViewerCommand::SyncActiveIndex { index });
                    }
                }
                ViewerUiIntent::ManhwaScrollToIndex(index) => {
                    self.manhwa_scroll_to_idx = Some(index);
                }
                ViewerUiIntent::Domain(cmd) => {
                    if matches!(
                        cmd,
                        ViewerCommand::SetViewMode {
                            mode: ViewerViewMode::Vertical
                        }
                    ) {
                        self.manhwa_scroll_to_idx = self.state_rx.borrow().current_index;
                    }
                    self.submit_command(cmd);
                }
                ViewerUiIntent::ToggleFullscreen => {
                    let current = ctx
                        .input(|i| i.viewport().fullscreen)
                        .unwrap_or(self.is_fullscreen);
                    let next = !current;
                    self.is_fullscreen = next;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(next));
                }
                ViewerUiIntent::ToggleFilmstrip => {
                    let next = !self.prefs.show_filmstrip;
                    self.set_filmstrip_visible(ctx, next);
                }
                ViewerUiIntent::ToggleFilmstripOverlay => {
                    self.config.filmstrip.overlay = !self.config.filmstrip.overlay;
                    self.prefs
                        .sync_into_config_and_save(&mut self.config, &self.config_file_path);
                    ctx.request_repaint();
                }
                ViewerUiIntent::ToggleColorPanel => {
                    self.show_color_panel = !self.show_color_panel;
                    self.sidebar_dock.set_floating("color_adjust", false);
                    if self.show_color_panel {
                        self.sidebar_dock.set_collapsed("color_adjust", false);
                    }
                }
                ViewerUiIntent::ToggleQuickEditPanel => {
                    self.show_quick_edit_panel = !self.show_quick_edit_panel;
                    self.sidebar_dock.set_floating("quick_edit", false);
                    if self.show_quick_edit_panel {
                        self.sidebar_dock.set_collapsed("quick_edit", false);
                        self.show_color_panel = false;
                    }
                }
                ViewerUiIntent::OpenExportDialog | ViewerUiIntent::OpenPrintDialog => {
                    self.toolbar_overflow_open = false;
                    self.workspace_menu_open = false;
                    self.canvas_context_menu_open = false;
                    self.export_draft.mode = if matches!(intent, ViewerUiIntent::OpenPrintDialog) {
                        ExportMode::Print
                    } else {
                        ExportMode::Export
                    };
                    if self.export_draft.mode == ExportMode::Print {
                        // Print always needs a PDF page; the printer list is fetched lazily below.
                        self.print_destinations_requested = false;
                    }
                    if self.export_draft.output.trim().is_empty() {
                        self.export_draft.output_edited = false;
                    }
                    if self.export_draft.print_pdf_path.trim().is_empty() {
                        self.export_draft.print_pdf_edited = false;
                    }
                    self.export_draft
                        .refresh_suggested_path(&self.state_rx.borrow().clone());
                    self.export_dialog_open = true;
                }
                ViewerUiIntent::TogglePluginPanel(unique_id) => {
                    if let Some(pos) = self
                        .open_plugin_panels
                        .iter()
                        .position(|id| id == &unique_id)
                    {
                        self.open_plugin_panels.remove(pos);
                        if self
                            .plugin_panel_options_open
                            .as_ref()
                            .is_some_and(|(id, ..)| id == &unique_id)
                        {
                            self.plugin_panel_options_open = None;
                        }
                        if self.state_rx.borrow().region_tool.panel_unique_id()
                            == Some(unique_id.as_str())
                        {
                            self.submit_command(ViewerCommand::CancelPluginJob {
                                job_id: None,
                                plugin_id: None,
                            });
                            self.submit_command(ViewerCommand::SetPluginPanelTool {
                                panel_unique_id: unique_id,
                                pointer_mode: true,
                            });
                        }
                    } else {
                        self.open_plugin_panels.push(unique_id.clone());
                        self.sidebar_dock.set_floating(&unique_id, false);
                        self.sidebar_dock.set_collapsed(&unique_id, false);
                        if self.state_rx.borrow().plugin_catalog.is_none() {
                            self.submit_command(ViewerCommand::PluginList { refresh: false });
                        }
                        if let Some((pid, panel_id)) = unique_id
                            .strip_prefix("plugin:")
                            .and_then(|rest| rest.split_once(':'))
                        {
                            self.submit_command(ViewerCommand::PluginWarmup {
                                plugin_id: pid.to_owned(),
                                panel_id: Some(panel_id.to_owned()),
                            });
                        }
                        let is_region_panel = self
                            .state_rx
                            .borrow()
                            .plugin_catalog
                            .as_ref()
                            .and_then(|c| c.find_panel(&unique_id))
                            .is_some_and(|(_, spec)| {
                                spec.tool_mode
                                    == fw_protocol::plugin::PluginPanelToolMode::RegionSelect
                            });
                        if is_region_panel {
                            self.submit_command(ViewerCommand::SetPluginPanelTool {
                                panel_unique_id: unique_id,
                                pointer_mode: false,
                            });
                        }
                    }
                    self.prefs.open_plugin_panels = self.open_plugin_panels.clone();
                    ctx.request_repaint();
                }
                ViewerUiIntent::TogglePluginPanelOptions {
                    unique_id,
                    anchor,
                    button_rect,
                } => {
                    if self
                        .plugin_panel_options_open
                        .as_ref()
                        .is_some_and(|(id, ..)| id == &unique_id)
                    {
                        self.plugin_panel_options_open = None;
                    } else {
                        self.plugin_panel_options_open = Some((unique_id, anchor, button_rect));
                    }
                    ctx.request_repaint();
                }
                ViewerUiIntent::SetPluginPanelToolMode {
                    unique_id,
                    pointer_mode,
                } => {
                    self.submit_command(ViewerCommand::SetPluginPanelTool {
                        panel_unique_id: unique_id,
                        pointer_mode,
                    });
                    ctx.request_repaint();
                }
                ViewerUiIntent::UpdatePluginParams {
                    plugin_id,
                    params,
                    cancel_active,
                } => {
                    self.submit_command(ViewerCommand::SetPluginParams {
                        plugin_id,
                        params,
                        cancel_active,
                    });
                }
                ViewerUiIntent::InvokePluginQuickAction {
                    plugin_id,
                    action_id,
                    hook,
                    panel_id,
                } => {
                    let state_snap = self.state_rx.borrow().clone();
                    if state_snap.plugin_catalog.is_none() {
                        self.submit_command(ViewerCommand::PluginList { refresh: false });
                    }
                    let req = viewer_protocol::ViewerPluginActionRequest {
                        plugin_id,
                        action_id,
                        hook,
                        panel_id,
                        params: Default::default(),
                        region: None,
                        target_region_id: None,
                        preview: false,
                    };
                    self.submit_command(ViewerCommand::InvokePluginAction { request: req });
                }
                ViewerUiIntent::RetryPluginRegion {
                    panel_unique_id,
                    region_id,
                } => {
                    let state_snap = self.state_rx.borrow().clone();
                    let panel_state = state_snap.plugin_panels.get(&panel_unique_id);
                    let rid = region_id
                        .or_else(|| panel_state.and_then(|p| p.selected_region_id.clone()));
                    let selection = rid
                        .as_deref()
                        .and_then(|id| {
                            panel_state.and_then(|p| p.regions.iter().find(|e| e.region_id == id))
                        })
                        .map(RegionSelection::from_entry)
                        .or_else(|| {
                            self.last_plugin_region
                                .as_ref()
                                .filter(|(uid, _)| uid == &panel_unique_id)
                                .map(|(_, sel)| *sel)
                        });
                    if let Some((sel, (summary, panel_spec))) = selection.zip(
                        state_snap
                            .plugin_catalog
                            .as_ref()
                            .and_then(|c| c.find_panel(&panel_unique_id)),
                    ) {
                        let action_id = panel_spec.region_action_id.as_deref().unwrap_or("run");
                        let hook = panel_spec
                            .actions
                            .iter()
                            .find(|a| a.id == action_id)
                            .and_then(|a| a.hook.as_deref())
                            .or(Some(fw_protocol::plugin::HOOK_IMAGE_REGION_ACTION));
                        let request = sel.action_request(
                            &summary.id,
                            action_id,
                            hook,
                            Some(&panel_spec.id),
                            &summary.effective_params(),
                            rid,
                        );
                        self.submit_command(ViewerCommand::InvokePluginAction { request });
                    } else {
                        self.set_notice("No region to retry");
                    }
                }
                ViewerUiIntent::OpenPluginOutputPath(path) => {
                    if !path.trim().is_empty() {
                        self.submit_command(ViewerCommand::Open { path });
                    }
                }
                ViewerUiIntent::ToggleAppearance => {
                    self.prefs.show_settings_dialog = !self.prefs.show_settings_dialog;
                }
                ViewerUiIntent::ToggleInfo => {
                    self.prefs.show_info = !self.prefs.show_info;
                    self.sidebar_dock.set_floating("info", false);
                    if self.prefs.show_info {
                        self.sidebar_dock.set_collapsed("info", false);
                    }
                }
                ViewerUiIntent::ToggleInspector => {
                    self.prefs.show_inspector = !self.prefs.show_inspector;
                    self.sidebar_dock.set_floating("inspector", false);
                    if self.prefs.show_inspector {
                        self.sidebar_dock.set_collapsed("inspector", false);
                    }
                }
                ViewerUiIntent::SetThemeMode(mode) => {
                    self.prefs.theme_mode = mode;
                    self.prefs
                        .sync_into_config_and_save(&mut self.config, &self.config_file_path);
                }
                ViewerUiIntent::ResetLayoutRequested => {
                    self.prefs.show_info = false;
                    self.prefs.show_inspector = false;
                    self.prefs.show_filmstrip = false;
                    self.show_color_panel = false;
                    self.open_plugin_panels.clear();
                    self.plugin_panel_options_open = None;
                    self.prefs.open_plugin_panels.clear();
                    self.sidebar_dock = SidebarDockState::new(VIEWER_SIDEBAR_PANELS);
                }
                ViewerUiIntent::EditImageRequested => {
                    let target = self
                        .current_active_path()
                        .map(|p| Self::resolve_backing_fs_path(&p));
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageEditor"),
                    );
                    if let Err(e) = launch_viewer_companion_editor(
                        &self.config.apps.editor,
                        target.as_deref(),
                        token.as_deref(),
                    ) {
                        self.set_notice(e);
                    }
                }
                ViewerUiIntent::BackToManagerRequested => {
                    let target = self
                        .current_active_path()
                        .map(|p| Self::resolve_backing_fs_path(&p));
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageManager"),
                    );
                    if let Err(e) = launch_viewer_companion_manager(
                        &self.config.apps.manager,
                        target.as_deref(),
                        token.as_deref(),
                    ) {
                        self.set_notice(e);
                    }
                }
                ViewerUiIntent::OpenPluginSettings(plugin_id) => {
                    self.prefs.settings_tab = 4;
                    self.prefs.show_settings_dialog = true;
                    if let Some(pid) = plugin_id
                        && !pid.trim().is_empty()
                    {
                        comp_egui_kit::request_open_plugin_settings_modal(ctx, pid);
                    }
                    ctx.request_repaint();
                }
                ViewerUiIntent::CopyText(text) => {
                    if text.trim().is_empty() {
                        self.set_notice("No text to copy");
                    } else if let Err(e) = self.clipboard.copy_text(ctx, &text) {
                        self.set_notice(format!("Copy failed: {e}"));
                    } else {
                        self.set_notice("Copied text");
                    }
                }
                ViewerUiIntent::RegionSelectionTooSmall => {
                    self.set_notice("Selection is too small — drag a larger region");
                }
                ViewerUiIntent::RegionSelectionUnsupported => {
                    self.set_notice("Region selection is available in Single page view");
                }
                ViewerUiIntent::QuitRequested => {
                    self.thumb_coord.shutdown();
                    let _ = self.quit_tx.send(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        ctx.request_repaint();
    }

    fn publish_filmstrip_diagnostics(&self, state: &ViewerState) -> FilmstripDiagnostics {
        let cs = self.thumb_coord.stats_snapshot();
        let diag = FilmstripDiagnostics {
            visible: cs.visible,
            visibility_epoch: cs.visibility_epoch,
            collection_epoch: state.collection_epoch,
            playlist_len: state.playlist.len(),
            selected_item_id: state.active_item_id,
            viewport_range: self.filmstrip_view.last_viewport_range,
            overscan_range: self.filmstrip_view.last_overscan_range,
            target_bucket_px: cs.target_bucket_px,
            demanded_count: cs.demanded_count,
            queued_visible: cs.queued_visible,
            queued_overscan: cs.queued_overscan,
            inflight_workers: cs.inflight_workers,
            ready_visible_count: self.filmstrip_view.last_ready_visible_count,
            ram_cache_entries: cs.ram_cache_entries,
            ram_cache_bytes: cs.ram_cache_bytes,
            ram_cache_budget_bytes: cs.ram_cache_budget_bytes,
            ram_cache_hits: cs.ram_cache_hits,
            ram_cache_misses: cs.ram_cache_misses,
            gpu_cache_entries: self.thumb_textures.entry_count(),
            gpu_cache_bytes: self.thumb_textures.used_bytes(),
            gpu_cache_budget_bytes: self.thumb_textures.budget_bytes(),
            negative_cache_entries: cs.negative_cache_entries,
            error_count: cs.error_count,
            stale_or_cancelled_count: cs.stale_or_cancelled_count,
            last_decode_ms: cs.last_decode_ms,
            last_frame_uploads: self.thumb_textures.last_frame_uploads(),
        };
        if let Ok(mut guard) = self.filmstrip_diag_slot.write() {
            *guard = diag.clone();
        }
        diag
    }

    fn drain_debug_channel(&mut self) {
        while let Ok(cmd) = self.debug_rx.try_recv() {
            match cmd {
                GuiDebugCommand::CaptureScreenshot { request, reply } => {
                    let now = Instant::now();
                    let timeout = Duration::from_millis(request.timeout_ms.clamp(50, 30_000));
                    self.pending_screenshots.push_back(PendingScreenshot {
                        request,
                        enqueued_at: now,
                        deadline: now + timeout,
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
                    let min_w = self.config.window.min_width_pt.max(380) as f32;
                    let min_h = self.config.window.min_height_pt.max(300) as f32;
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
                        self.startup_fit_done = true;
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
                        if matches!(request.action, WindowControlAction::Restore) {
                            self.startup_fit_done = true;
                        }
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

    fn has_pending_debug_work(&self) -> bool {
        !self.pending_screenshots.is_empty()
            || !self.pending_ui_trees.is_empty()
            || !self.pending_actions.is_empty()
            || self.pending_window_cmd.is_some()
    }

    fn process_pending_actions(&mut self, ctx: &egui::Context) {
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

        if self.pending_actions.is_empty() {
            return;
        }
        let actions = std::mem::take(&mut self.pending_actions);
        for (req, reply) in actions {
            if req.target_id == "window-root" || req.target_id == "root" {
                let min_w = self.config.window.min_width_pt.max(380) as f32;
                let min_h = self.config.window.min_height_pt.max(300) as f32;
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
                            self.startup_fit_done = true;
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
            // Idempotent Filmstrip visibility bridge (`photon-image-viewerctl filmstrip --visible <bool>`)
            if req.target_id == "filmstrip" {
                match req.action.as_str() {
                    "set_visible:true" => {
                        self.set_filmstrip_visible(ctx, true);
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                        let _ = reply.send(Ok(true));
                        continue;
                    }
                    "set_visible:false" => {
                        self.set_filmstrip_visible(ctx, false);
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                        let _ = reply.send(Ok(true));
                        continue;
                    }
                    "clear_cache" => {
                        self.thumb_coord.clear_ram_cache();
                        self.thumb_textures.clear();
                        ctx.request_repaint();
                        let _ = reply.send(Ok(true));
                        continue;
                    }
                    _ => {}
                }
            }

            if req.action != "click" {
                let _ = reply.send(Err(ProtocolError::new(
                    ERR_INVALID_REQUEST,
                    format!("unsupported GUI action '{}': expected 'click'", req.action),
                )));
                continue;
            }
            let Some(node) = self.last_nodes.iter().find(|n| n.id == req.target_id) else {
                let _ = reply.send(Err(ProtocolError::new(
                    ERR_TARGET_UNAVAILABLE,
                    format!("semantic node '{}' not found in UI tree", req.target_id),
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
                    format!("semantic node '{}' has no clickable bounds", req.target_id),
                )));
                continue;
            };
            let center = rect.center();
            self.injected_events.push(egui::Event::PointerMoved(center));
            self.injected_events.push(egui::Event::PointerButton {
                pos: center,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            self.injected_events.push(egui::Event::PointerButton {
                pos: center,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
            let _ = reply.send(Ok(true));
        }
    }

    fn fulfill_ui_trees(&mut self) {
        if self.pending_ui_trees.is_empty() || self.frame_id == 0 {
            return;
        }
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
            rendered_revision: self.rendered_revision,
            rendered_generation: self.rendered_generation,
            window_size: self.last_window_size,
            pixels_per_point: self.last_ppp,
            scope_note:
                "application-declared semantic UI descriptors (visible viewport nodes only)"
                    .to_owned(),
            nodes,
        };
        for reply in self.pending_ui_trees.drain(..) {
            let _ = reply.send(Ok(report.clone()));
        }
    }

    fn process_pending_screenshots(
        &mut self,
        ctx: &egui::Context,
        is_loading: bool,
        scan_in_progress: bool,
    ) {
        if self.pending_screenshots.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut still_waiting = VecDeque::new();

        while let Some(item) = self.pending_screenshots.pop_front() {
            let rev_ok = item
                .request
                .min_revision
                .is_none_or(|min| self.rendered_revision >= min);
            let gen_ok = item
                .request
                .min_generation
                .is_none_or(|min| self.rendered_generation >= min);
            let settled = (!is_loading && !self.last_pending_more_tiles)
                || item.request.min_generation.is_none();

            let wait_thumbs =
                item.request.target_window.as_deref() == Some(SCREENSHOT_WAIT_THUMBS_TAG);
            let thumbs_ok = if wait_thumbs && self.prefs.show_filmstrip {
                !scan_in_progress
                    && self
                        .thumb_coord
                        .are_visible_tiles_settled(&self.filmstrip_view.last_visible_paths)
                    && self.filmstrip_view.last_ready_visible_count
                        >= self.filmstrip_view.last_visible_paths.len().saturating_sub(
                            self.thumb_coord.stats_snapshot().negative_cache_entries,
                        )
            } else {
                true
            };

            if self.frame_id >= 1 && rev_ok && gen_ok && settled && thumbs_ok {
                let req_id = item.request.request_id.clone();
                let safe_stem =
                    sanitize_instance_id(&req_id).unwrap_or_else(|_| format!("shot-{}", now_ms()));
                let artifact_path = self.paths.screenshot_dir.join(format!("{safe_stem}.png"));
                let enqueued_at = item.enqueued_at;
                let frame_id = self.frame_id;
                let rendered_rev = self.rendered_revision;
                let rendered_gen = self.rendered_generation;
                let rt = self.rt_handle.clone();
                let reply = item.reply;

                request_viewport_screenshot(ctx, move |raw| {
                    let latency_ms = enqueued_at.elapsed().as_secs_f64() * 1000.0;
                    rt.spawn_blocking(move || {
                        let res = (|| -> Result<ScreenshotArtifact, ProtocolError> {
                            let png_bytes = encode_png_rgba8(raw.width, raw.height, &raw.rgba8)
                                .map_err(|e| ProtocolError::new(e.code(), e.to_string()))?;
                            if png_bytes.len() > MAX_SCREENSHOT_ARTIFACT_BYTES {
                                return Err(ProtocolError::new(
                                    "artifact_too_large",
                                    format!(
                                        "encoded PNG ({} bytes) exceeds limit ({MAX_SCREENSHOT_ARTIFACT_BYTES} bytes)",
                                        png_bytes.len()
                                    ),
                                ));
                            }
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
                                scope_note: "egui OpenGL viewport framebuffer (excludes native OS window decorations/dialogs)".to_owned(),
                            })
                        })();
                        let _ = reply.send(res);
                    });
                });
            } else if now >= item.deadline {
                let _ = item.reply.send(Err(ProtocolError::new(
                    ERR_BARRIER_UNMET,
                    format!(
                        "screenshot consistency barrier unmet before deadline (rendered_revision={}, rendered_generation={}, loading={is_loading}, thumbs_ok={thumbs_ok})",
                        self.rendered_revision, self.rendered_generation
                    ),
                )));
            } else {
                still_waiting.push_back(item);
            }
        }

        if !still_waiting.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.pending_screenshots = still_waiting;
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

impl eframe::App for ViewerEguiApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !self.injected_events.is_empty() {
            raw_input.events.append(&mut self.injected_events);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.service_focus_request(ctx, frame);
        if *self.quit_rx.borrow() && !self.close_sent {
            self.close_sent = true;
            self.thumb_coord.shutdown();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.drain_debug_channel();
        if self.has_pending_debug_work() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ui_t0 = Instant::now();
        let ctx = ui.ctx().clone();
        self.service_focus_request(&ctx, frame);
        if ctx.input(|i| i.viewport().close_requested()) {
            self.thumb_coord.shutdown();
            let _ = self.quit_tx.send(true);
        }

        self.drain_debug_channel();
        self.thumb_textures.begin_frame();
        if self.prefs.show_filmstrip {
            let _ = self.thumb_coord.poll_results();
        }

        // Poll non-blocking native Open Files / Open Folder dialogs + OS Drag-and-Drop
        if let Some(selected_paths) = self.open_dialog.poll()
            && !selected_paths.is_empty()
        {
            let paths: Vec<String> = selected_paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let cmd = if paths.len() == 1 {
                ViewerCommand::Open {
                    path: paths[0].clone(),
                }
            } else {
                ViewerCommand::OpenFiles { paths }
            };
            self.submit_command(cmd);
        }

        if let Some(Some(folder_path)) = self.open_folder_dialog.poll() {
            self.submit_command(ViewerCommand::Open {
                path: folder_path.to_string_lossy().into_owned(),
            });
        }

        if let Some(res) = self.open_with_dialog.poll() {
            match res {
                Ok(()) => self.set_notice("Opened external application picker"),
                Err(e) => self.set_notice(format!("Open With failed: {e}")),
            }
        }

        if let Some(dest_opt) = self.copy_to_dialog.poll() {
            let src_opt = self.pending_copy_src.take();
            if let (Some(src), Some(dest_dir)) = (src_opt, dest_opt) {
                match copy_file_to_dir(&src, &dest_dir, false) {
                    Ok(dst) => self.set_notice(format!("Copied to {}", dst.display())),
                    Err(e) if e.starts_with("exists:") => {
                        self.pending_confirm =
                            Some(PendingConfirmOp::OverwriteCopy { src, dest_dir });
                        self.confirm_open = true;
                    }
                    Err(e) => self.set_notice(e),
                }
            }
        }

        if let Some(dest_opt) = self.move_to_dialog.poll() {
            let src_opt = self.pending_move_src.take();
            if let (Some(src), Some(dest_dir)) = (src_opt, dest_opt) {
                match move_file_to_dir(&src, &dest_dir, false) {
                    Ok(dst) => {
                        self.set_notice(format!("Moved to {}", dst.display()));
                        self.submit_command(ViewerCommand::RemoveCurrentItem);
                    }
                    Err(e) if e.starts_with("exists:") => {
                        self.pending_confirm =
                            Some(PendingConfirmOp::OverwriteMove { src, dest_dir });
                        self.confirm_open = true;
                    }
                    Err(e) => self.set_notice(e),
                }
            }
        }

        if let Some(cmd_opt) = self.companion_app_dialog.poll()
            && let (Some(role), Some(cmd_path)) = (self.pending_companion_role.take(), cmd_opt)
        {
            apply_picked_companion_command_to_draft(
                &ctx,
                role,
                cmd_path.to_string_lossy().into_owned(),
            );
        } else if !self.companion_app_dialog.is_open() {
            self.pending_companion_role = None;
        }

        if let Some(Some(font_path)) = self.custom_font_dialog.poll() {
            apply_picked_custom_font_to_draft(&ctx, font_path.to_string_lossy().into_owned());
        }
        if let Some(Some(plugin_dir)) = self.install_plugin_dialog.poll()
            && apply_picked_plugin_install(&ctx, &plugin_dir)
            && self.state_rx.borrow().plugin_catalog.is_some()
        {
            self.submit_command(ViewerCommand::PluginList { refresh: true });
        }
        if let Some(Some(py_path)) = self.python_bin_dialog.poll() {
            apply_picked_global_python_bin(&ctx, &py_path);
        }

        if let Some((_, expires)) = &self.status_notice
            && Instant::now() >= *expires
        {
            self.status_notice = None;
        }

        let drop_poll = poll_file_drop(&ctx);
        let system_dialog_open = self.open_dialog.is_open()
            || self.open_folder_dialog.is_open()
            || self.open_with_dialog.is_open()
            || self.copy_to_dialog.is_open()
            || self.move_to_dialog.is_open()
            || self.companion_app_dialog.is_open()
            || self.custom_font_dialog.is_open()
            || self.install_plugin_dialog.is_open()
            || self.python_bin_dialog.is_open();
        let ui_locked = system_dialog_open
            || self.prefs.show_settings_dialog
            || self.confirm_open
            || self.export_dialog_open
            || self.export_path_dialog.is_open();

        if !ui_locked && !drop_poll.dropped_paths.is_empty() {
            let paths: Vec<String> = drop_poll
                .dropped_paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let cmd = if paths.len() == 1 {
                ViewerCommand::Open {
                    path: paths[0].clone(),
                }
            } else {
                ViewerCommand::OpenFiles { paths }
            };
            self.submit_command(cmd);
        }

        // Synchronize Shared GUI Kit: DPI/Anti-Double-Scale -> Builtin Noto / Policy Fonts -> Studio Theme
        let scale_state = self
            .dpi_ctl
            .sync(&ctx, self.prefs.ui_scale_pct, self.prefs.font_scale_pct)
            .clone();
        let font_policy = self.prefs.font_policy();
        self.active_font = self
            .font_mgr
            .sync_policy(&ctx, scale_state.desktop, &font_policy);
        self.theme_ctl.sync(
            &ctx,
            self.prefs.theme_mode,
            scale_state.effective_font_scale,
            &self.active_font.egui_family,
        );
        comp_egui_kit::set_use_svg_icons(&ctx, self.prefs.use_svg_icons);
        comp_egui_kit::apply_anti_aliasing(&ctx, self.prefs.anti_aliasing);

        let mut intents = Vec::new();

        let is_fullscreen_now = ctx
            .input(|i| i.viewport().fullscreen)
            .unwrap_or(self.is_fullscreen);
        self.is_fullscreen = is_fullscreen_now;

        let fit_mode_active = self.state_rx.borrow().fit_to_window;
        let active_view_mode = self.state_rx.borrow().view_mode;
        let base_zoom_scale = self.last_effective_pixel_scale.max(0.01);

        // Keyboard shortcuts (locked while a system modal dialog or text input widget is active)
        if !ui_locked && !ctx.egui_wants_keyboard_input() {
            ctx.input(|input| {
                let cmd = input.modifiers.command;
                let shift = input.modifiers.shift;
                let alt = input.modifiers.alt;
                let no_mods = !cmd && !shift && !alt;
                let make_zoom = |factor: f32| -> ViewerCommand {
                    if active_view_mode == ViewerViewMode::Vertical {
                        ViewerCommand::ZoomBy { factor }
                    } else if fit_mode_active {
                        ViewerCommand::SetZoom {
                            zoom: (base_zoom_scale * factor).clamp(0.05, 64.0),
                        }
                    } else {
                        ViewerCommand::ZoomBy { factor }
                    }
                };
                if input.key_pressed(Key::ArrowRight) && !cmd && !alt {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::Next));
                } else if input.key_pressed(Key::ArrowLeft) && !cmd && !alt {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::Previous));
                } else if input.key_pressed(Key::S) && no_mods {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::SetViewMode {
                        mode: ViewerViewMode::Single,
                    }));
                } else if input.key_pressed(Key::D) && no_mods {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::SetViewMode {
                        mode: ViewerViewMode::Dual,
                    }));
                } else if input.key_pressed(Key::M) && no_mods {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::SetViewMode {
                        mode: ViewerViewMode::Vertical,
                    }));
                } else if (input.key_pressed(Key::Equals) || input.key_pressed(Key::Plus)) && !alt {
                    intents.push(ViewerUiIntent::Domain(make_zoom(1.25)));
                } else if input.key_pressed(Key::Minus) && !alt {
                    intents.push(ViewerUiIntent::Domain(make_zoom(0.8)));
                } else if input.key_pressed(Key::Num1) && no_mods {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::SetActualSize));
                } else if (input.key_pressed(Key::Num0) && no_mods)
                    || (input.key_pressed(Key::R) && no_mods)
                {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::ResetView));
                } else if shift && !cmd && !alt && input.key_pressed(Key::R) {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::ResetRotation));
                } else if (input.key_pressed(Key::OpenBracket) && no_mods)
                    || (cmd && !shift && !alt && input.key_pressed(Key::L))
                {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::RotateLeft));
                } else if (input.key_pressed(Key::CloseBracket) && no_mods)
                    || (cmd && !shift && !alt && input.key_pressed(Key::R))
                {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::RotateRight));
                } else if input.key_pressed(Key::F5) && no_mods {
                    intents.push(ViewerUiIntent::RefreshRequested);
                } else if input.key_pressed(Key::F11) && no_mods {
                    intents.push(ViewerUiIntent::ToggleFullscreen);
                } else if (input.key_pressed(Key::V) && no_mods)
                    || (shift && !cmd && !alt && input.key_pressed(Key::H))
                {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::FlipVertical));
                } else if input.key_pressed(Key::H) && no_mods {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::FlipHorizontal));
                } else if input.key_pressed(Key::A) && no_mods {
                    intents.push(ViewerUiIntent::ToggleColorPanel);
                } else if input.key_pressed(Key::E) && no_mods {
                    intents.push(ViewerUiIntent::EditImageRequested);
                } else if input.key_pressed(Key::F) && no_mods {
                    intents.push(ViewerUiIntent::ToggleFilmstrip);
                } else if input.key_pressed(Key::Q) && no_mods && !self.prefs.show_settings_dialog {
                    intents.push(ViewerUiIntent::ToggleQuickEditPanel);
                } else if cmd && shift && !alt && input.key_pressed(Key::E) {
                    intents.push(ViewerUiIntent::OpenExportDialog);
                } else if cmd && !shift && !alt && input.key_pressed(Key::P) {
                    intents.push(ViewerUiIntent::OpenPrintDialog);
                } else if input.key_pressed(Key::I) && no_mods {
                    intents.push(ViewerUiIntent::ToggleInfo);
                } else if input.key_pressed(Key::N) && no_mods {
                    intents.push(ViewerUiIntent::ToggleInspector);
                } else if cmd && !shift && !alt && input.key_pressed(Key::Comma) {
                    intents.push(ViewerUiIntent::ToggleAppearance);
                } else if cmd && shift && !alt && input.key_pressed(Key::C) {
                    intents.push(ViewerUiIntent::CopyPathRequested);
                } else if cmd && !shift && !alt && input.key_pressed(Key::C) {
                    intents.push(ViewerUiIntent::CopyImageContentRequested);
                } else if shift && !cmd && !alt && input.key_pressed(Key::Delete) {
                    intents.push(ViewerUiIntent::DeletePermanentRequested);
                } else if input.key_pressed(Key::Delete) && no_mods {
                    intents.push(ViewerUiIntent::MoveToTrashRequested);
                } else if cmd && shift && !alt && input.key_pressed(Key::T) {
                    if self.prefs.toolbar.placement == ToolbarPlacement::Hud {
                        self.hud_reveal_until = Some(
                            Instant::now()
                                + Duration::from_millis(u64::from(
                                    self.prefs.toolbar.hud_auto_hide_ms.clamp(300, 5000),
                                )),
                        );
                        ctx.request_repaint();
                    }
                } else if cmd && shift && !alt && input.key_pressed(Key::O) {
                    intents.push(ViewerUiIntent::OpenFolderDialogRequested);
                } else if cmd && !shift && !alt && input.key_pressed(Key::O) {
                    intents.push(ViewerUiIntent::OpenDialogRequested);
                } else if cmd && !shift && !alt && input.key_pressed(Key::Q) {
                    intents.push(ViewerUiIntent::QuitRequested);
                } else if input.key_pressed(Key::Escape)
                    && (self.canvas_context_menu_open
                        || self.reader_options_open
                        || self.workspace_menu_open
                        || self.toolbar_overflow_open)
                {
                    // Dismiss the topmost popover first; quitting must never be the result of
                    // closing a menu the user just opened.
                    self.canvas_context_menu_open = false;
                    self.reader_options_open = false;
                    self.workspace_menu_open = false;
                    self.toolbar_overflow_open = false;
                } else if input.key_pressed(Key::Escape)
                    && !self.state_rx.borrow().region_tool.is_inactive()
                    && let Some(cmd) =
                        components::region_tool::escape_command(&self.state_rx.borrow())
                {
                    // Escape walks the region tool state machine: drag → job → armed → result.
                    intents.push(ViewerUiIntent::Domain(cmd));
                } else if input.key_pressed(Key::Escape) && is_fullscreen_now {
                    intents.push(ViewerUiIntent::ToggleFullscreen);
                } else if input.key_pressed(Key::Escape)
                    && (self.show_color_panel
                        || !self.open_plugin_panels.is_empty()
                        || self.show_quick_edit_panel)
                {
                    self.show_color_panel = false;
                    self.open_plugin_panels.clear();
                    self.plugin_panel_options_open = None;
                    self.prefs.open_plugin_panels.clear();
                    self.show_quick_edit_panel = false;
                } else if input.key_pressed(Key::Escape) {
                    intents.push(ViewerUiIntent::QuitRequested);
                } else if no_mods && !self.prefs.show_settings_dialog {
                    let pressed_letter = input.events.iter().find_map(|ev| match ev {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } if !modifiers.command
                            && !modifiers.ctrl
                            && !modifiers.shift
                            && !modifiers.alt
                            && *key >= Key::A
                            && *key <= Key::Z =>
                        {
                            Some(key.name().to_owned())
                        }
                        _ => None,
                    });
                    if let Some(key_name) = pressed_letter {
                        let state_ref = self.state_rx.borrow();
                        if state_ref.plugin_catalog.is_some() {
                            if let Some(intent) = find_plugin_shortcut_intent(&state_ref, &key_name)
                            {
                                intents.push(intent);
                            }
                        } else {
                            self.pending_plugin_shortcut = Some(key_name);
                            intents.push(ViewerUiIntent::Domain(ViewerCommand::PluginList {
                                refresh: false,
                            }));
                        }
                    }
                }
            });
        }

        if let Some(pending_key) = self.pending_plugin_shortcut.take() {
            let state_ref = self.state_rx.borrow();
            if state_ref.plugin_catalog.is_some() {
                if let Some(intent) = find_plugin_shortcut_intent(&state_ref, &pending_key) {
                    intents.push(intent);
                }
            } else {
                self.pending_plugin_shortcut = Some(pending_key);
            }
        }

        let state = self.state_rx.borrow().clone();
        let active_frame = self.frame_rx.borrow().clone();

        // Persist observed physical monitor size & native PPP hint once per session so the
        // *next* startup fits directly at Frame 0 with zero initial oversized window flash.
        let reported_mon = ctx.input(|i| i.viewport().monitor_size);
        if !self.last_monitor_saved
            && let Some(mon) = reported_mon
            && mon.x >= 640.0
            && mon.y >= 480.0
        {
            self.last_monitor_saved = true;
            let mw = mon.x.round() as u32;
            let mh = mon.y.round() as u32;
            let ppp_milli = (scale_state.native_pixels_per_point * 1000.0)
                .round()
                .max(500.0) as u32;
            if self.prefs.last_monitor_w_pt != Some(mw)
                || self.prefs.last_monitor_h_pt != Some(mh)
                || self.prefs.last_native_ppp_milli != Some(ppp_milli)
            {
                self.prefs.last_monitor_w_pt = Some(mw);
                self.prefs.last_monitor_h_pt = Some(mh);
                self.prefs.last_native_ppp_milli = Some(ppp_milli);
                self.prefs.save_ui_state(
                    &self.paths.ui_state_file(),
                    self.config.window.remember_ui_state,
                );
            }
        }

        // Smart `AutoFit` startup window sizing: always verify against the compositor's real
        // `monitor_size` and `pixels_per_point` once mapped (critical on Wayland where Frame 0
        // lacks monitor hints and `InnerSize` takes several frames to configure).
        if !self.startup_fit_done
            && self.frame_id >= 1
            && self.config.window.startup_fit == StartupWindowFitMode::AutoFit
            && state.load_status == LoadStatus::Ready
            && let Some(info) = &state.image_info
        {
            let (is_max, is_fs) = ctx.input(|i| {
                (
                    i.viewport().maximized == Some(true),
                    i.viewport().fullscreen == Some(true),
                )
            });
            if is_max || is_fs {
                self.startup_fit_done = true;
            } else if reported_mon.is_none() && self.startup_fit_attempts < 6 {
                self.startup_fit_attempts += 1;
                ctx.request_repaint();
            } else {
                let fallback_mon =
                    match (self.prefs.last_monitor_w_pt, self.prefs.last_monitor_h_pt) {
                        (Some(mw), Some(mh)) if mw >= 640 && mh >= 480 => {
                            egui::Vec2::new(mw as f32, mh as f32)
                        }
                        _ => egui::Vec2::new(1280.0, 820.0),
                    };
                let mon = reported_mon.unwrap_or(fallback_mon);
                let extra_panels: Vec<&str> =
                    self.open_plugin_panels.iter().map(String::as_str).collect();
                let chrome_size_pt = viewer_startup_chrome_size_with_toolbar_pt(
                    self.prefs.show_info,
                    self.prefs.show_inspector,
                    self.show_color_panel,
                    self.show_quick_edit_panel,
                    &extra_panels,
                    &mut self.sidebar_dock,
                    self.prefs.show_filmstrip,
                    self.config.filmstrip.overlay,
                    self.prefs.tile_height_pt,
                    if self.prefs.toolbar.placement == ToolbarPlacement::Hud {
                        0.0
                    } else {
                        ToolbarMetrics::from_icon_size(self.prefs.toolbar_icon_size).bar_height
                    },
                );
                let fit = compute_startup_window_fit(StartupWindowFitInput {
                    image_size_px: [info.width, info.height],
                    monitor_size_pt: [mon.x, mon.y],
                    pixels_per_point: scale_state.effective_pixels_per_point,
                    chrome_size_pt,
                    max_screen_fraction: f32::from(self.config.window.max_screen_pct) / 100.0,
                    min_window_pt: viewer_min_window_pt(&self.config),
                });
                let cur_size = ctx.content_rect().size();
                let diff_w = (cur_size.x - fit.target_window_pt[0]).abs();
                let diff_h = (cur_size.y - fit.target_window_pt[1]).abs();
                if (diff_w <= 2.0 && diff_h <= 2.0 && reported_mon.is_some())
                    || self.startup_fit_attempts >= 16
                {
                    self.startup_fit_done = true;
                } else {
                    self.startup_fit_attempts += 1;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::Vec2::new(
                        fit.target_window_pt[0],
                        fit.target_window_pt[1],
                    )));
                    ctx.request_repaint();
                }
            }
        }

        self.semantics.clear();
        let screen_rect = ctx.content_rect();
        let ppp = ctx.pixels_per_point();
        let size_changed_now = self.last_content_size_pt.is_some_and(|[pw, ph]| {
            (screen_rect.width() - pw).abs() > 1.0 || (screen_rect.height() - ph).abs() > 1.0
        });
        if size_changed_now {
            self.last_resize_at = Some(Instant::now());
        }
        self.last_content_size_pt = Some([screen_rect.width(), screen_rect.height()]);
        let actively_resizing = self
            .last_resize_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(85));
        if actively_resizing && self.last_pending_more_tiles {
            ctx.request_repaint_after(Duration::from_millis(90));
        }
        self.last_window_size = [
            (screen_rect.width() * ppp).round().max(1.0) as u32,
            (screen_rect.height() * ppp).round().max(1.0) as u32,
        ];
        let (is_max_now, is_fs_now) = ctx.input(|i| {
            (
                i.viewport().maximized == Some(true),
                i.viewport().fullscreen == Some(true),
            )
        });
        self.last_window_maximized = is_max_now;
        if !is_max_now && !is_fs_now {
            self.last_normal_window_size_pt = [
                screen_rect.width().round().clamp(380.0, 7680.0) as u32,
                screen_rect.height().round().clamp(300.0, 4320.0) as u32,
            ];
        }
        self.last_ppp = ppp;
        self.sync_debug_title(&ctx);

        self.semantics.push(ViewportSemanticNode {
            id: "window-root".to_owned(),
            role: "window".to_owned(),
            label: "Photon Viewer".to_owned(),
            rect: Some(screen_rect),
            enabled: true,
            selected: false,
            visible: true,
            value: state.current_path.clone(),
        });

        let any_dialog_open = ui_locked;
        let toolbar_metrics = ToolbarMetrics::from_icon_size(self.prefs.toolbar_icon_size);
        let placement = self.prefs.toolbar.placement;
        let status_zone = egui::Rect::from_min_max(
            egui::Pos2::new(
                screen_rect.left(),
                (screen_rect.bottom() - DesignTokens::STATUSBAR_HEIGHT).max(screen_rect.top()),
            ),
            screen_rect.right_bottom(),
        );
        let ptr_pos = ctx.input(|i| {
            i.pointer.hover_pos().or_else(|| {
                i.pointer
                    .any_down()
                    .then(|| i.pointer.interact_pos())
                    .flatten()
            })
        });
        let bottom_hovered =
            ptr_pos.is_some_and(|p| status_zone.expand2(egui::vec2(0.0, 4.0)).contains(p));
        let plugin_panels: Vec<ViewerPluginPanelDesc> = collect_sidebar_plugin_panels(&state);
        let mut active_panel_ids: Vec<&str> =
            Vec::with_capacity(VIEWER_SIDEBAR_PANELS.len() + self.open_plugin_panels.len());
        if self.prefs.show_info {
            active_panel_ids.push("info");
        }
        if self.prefs.show_inspector {
            active_panel_ids.push("inspector");
        }
        if self.show_color_panel {
            active_panel_ids.push("color_adjust");
        }
        if self.show_quick_edit_panel {
            active_panel_ids.push("quick_edit");
        }
        for open_uid in &self.open_plugin_panels {
            if let Some(desc) = plugin_panels.iter().find(|p| &p.unique_id == open_uid) {
                active_panel_ids.push(desc.unique_id.as_str());
            }
        }
        let floating_hovered = ptr_pos.is_some_and(|p| {
            active_panel_ids.iter().copied().any(|pid| {
                self.sidebar_dock.is_floating(pid)
                    && self
                        .sidebar_dock
                        .floating_rect(pid)
                        .is_some_and(|[x, y, w, h]| {
                            let eff_h = if h > 1.0 {
                                h
                            } else if self.sidebar_dock.is_collapsed(pid) {
                                comp_egui_kit::sidebar::MIN_SIDEBAR_PANEL_HEIGHT + 4.0
                            } else {
                                self.sidebar_dock
                                    .natural_height(pid)
                                    .unwrap_or(280.0)
                                    .min(280.0)
                            };
                            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, eff_h))
                                .expand(6.0)
                                .contains(p)
                        })
            })
        });
        let filmstrip_overlay = self.config.filmstrip.overlay;

        ui.add_enabled_ui(!ui_locked, |ui| {
            let bottom_chrome_base = DesignTokens::STATUSBAR_HEIGHT
                + if placement == ToolbarPlacement::Bottom {
                    toolbar_metrics.bar_height
                } else {
                    0.0
                };
            // 1. Reserve bottom Status Bar (+ Bottom toolbar) gutter when Filmstrip is docked so
            //    neither the docked Right Sidebar nor the docked Filmstrip extends under them.
            if self.prefs.show_filmstrip && !filmstrip_overlay {
                egui::Panel::bottom("viewer_status_gutter")
                    .exact_size(bottom_chrome_base)
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |_| {});
            }

            let strip_diag = self.publish_filmstrip_diagnostics(&state);
            let prev_viewport_diag = self
                .viewport_diag_slot
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();

            // 2. Right sidebar with reorderable, collapsible panels.
            if state.content_generation != self.last_color_content_gen {
                self.last_color_content_gen = state.content_generation;
                if !self.color_params.is_identity() {
                    self.color_params.reset();
                    self.color_revision = 0;
                }
            }

            let mut region_intents: Vec<ViewerUiIntent> = Vec::new();
            if !self.show_color_panel {
                self.color_options_open = false;
            }
            if let Some((ref puid, ..)) = self.plugin_panel_options_open
                && !self.open_plugin_panels.iter().any(|open| open == puid)
            {
                self.plugin_panel_options_open = None;
            }

            const VIEWER_ALLOW_FLOATING_PANELS: bool = true;
            let io_diag = self.io_gate.diagnostics();
            let top_bar_factor = ctx.animate_bool_with_time(
                egui::Id::unique("viewer_sidebar_top_shift"),
                placement == ToolbarPlacement::Top && self.last_top_bar_visible,
                0.12,
            );
            let bot_tb_factor = ctx.animate_bool_with_time(
                egui::Id::unique("viewer_sidebar_bot_tb_shift"),
                placement == ToolbarPlacement::Bottom && self.last_top_bar_visible,
                0.12,
            );
            let bottom_bar_factor = if self.prefs.show_filmstrip {
                if filmstrip_overlay { 1.0 } else { 0.0 }
            } else {
                ctx.animate_bool_with_time(
                    egui::Id::unique("viewer_sidebar_bot_shift"),
                    self.last_bottom_bar_visible,
                    0.12,
                )
            };
            let top_inset = 8.0 + top_bar_factor * toolbar_metrics.bar_height;
            let bot_inset = 8.0
                + bottom_bar_factor * DesignTokens::STATUSBAR_HEIGHT
                + if self.prefs.show_filmstrip && !filmstrip_overlay {
                    0.0
                } else {
                    bot_tb_factor * toolbar_metrics.bar_height
                };

            let docked_ids: Vec<&str> = self.sidebar_dock.docked_visible_ids(&active_panel_ids);
            let floating_ids: Vec<&str> = self.sidebar_dock.floating_visible_ids(&active_panel_ids);
            let mut docked_sidebar_rect: Option<egui::Rect> = None;

            if !docked_ids.is_empty() {
                let ptr_drop_pos =
                    ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));

                let sb_resp = sidebar_container_side_styled(
                    ui,
                    "viewer_right_sidebar",
                    SidebarSide::Right,
                    SidebarDockStyle::CardTransparent,
                    top_inset,
                    bot_inset,
                    VIEWER_DEFAULT_SIDEBAR_WIDTH_PT,
                    248.0..=300.0,
                    |ui| {
                        let mut panel_rects: Vec<(&str, egui::Rect)> =
                            Vec::with_capacity(docked_ids.len());
                        let mut dragged_dropped: Option<(&str, egui::Pos2)> = None;
                        let total_vis = docked_ids.len();
                        let dock_avail_h = ui.available_height().max(90.0);
                        let expanded_count = docked_ids
                            .iter()
                            .filter(|pid| !self.sidebar_dock.is_collapsed(pid))
                            .count()
                            .max(1) as f32;
                        let fair_share_h = (dock_avail_h / expanded_count).max(120.0);

                        for (idx, &pid) in docked_ids.iter().enumerate() {
                            let can_up = self.sidebar_dock.can_move_step(&docked_ids, idx, -1);
                            let can_down = self.sidebar_dock.can_move_step(&docked_ids, idx, 1);
                            let is_pinned = self.sidebar_dock.is_pinned(pid);
                            let mut collapsed = self.sidebar_dock.is_collapsed(pid);
                            let has_below = idx + 1 < total_vis;
                            let max_height_pt = if collapsed {
                                None
                            } else if has_below {
                                let rem_reserve = ((total_vis - 1 - idx) as f32) * 140.0;
                                let default_cap = (dock_avail_h - rem_reserve).max(120.0);
                                let raw_h = self
                                    .sidebar_dock
                                    .split_height(pid)
                                    .unwrap_or_else(|| default_cap.min(fair_share_h));
                                let nat_cap = self
                                    .sidebar_dock
                                    .natural_height(pid)
                                    .map_or(raw_h, |nh| raw_h.min(nh.max(30.0)));
                                Some(nat_cap.clamp(30.0, (dock_avail_h - 38.0).max(30.0)))
                            } else {
                                None
                            };

                            let outcome: SidebarPanelOutcome = match pid {
                                "info" | "inspector" => sidebar_panel(
                                    ui,
                                    SidebarPanelSpec {
                                        id: pid,
                                        title: if pid == "info" { "Info" } else { "Inspector" },
                                        icon: Some(if pid == "info" {
                                            Icon::Info
                                        } else {
                                            Icon::Search
                                        }),
                                        has_options: false,
                                        pinned: is_pinned,
                                        allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                        floating: false,
                                        max_height_pt,
                                        ..Default::default()
                                    },
                                    &mut collapsed,
                                    can_up,
                                    can_down,
                                    |ui| {
                                        if pid == "info" {
                                            render_info_body(ui, &state);
                                        } else {
                                            render_inspector_body(
                                                ui,
                                                InspectorPanelCtx {
                                                    scale: &scale_state,
                                                    font_info: &self.active_font,
                                                    io_diag: &io_diag,
                                                    strip_diag: &strip_diag,
                                                    viewport_diag: &prev_viewport_diag,
                                                },
                                                &state,
                                            );
                                        }
                                    },
                                ),
                                "color_adjust" => sidebar_panel(
                                    ui,
                                    SidebarPanelSpec {
                                        id: pid,
                                        title: "Color & Light",
                                        icon: Some(Icon::ColorTune),
                                        has_options: true,
                                        pinned: is_pinned,
                                        allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                        floating: false,
                                        max_height_pt,
                                        ..Default::default()
                                    },
                                    &mut collapsed,
                                    can_up,
                                    can_down,
                                    |ui| {
                                        let color_can_apply = quick_edit_can_save_in_place(&state);
                                        let color_out = render_color_body(
                                            ui,
                                            &mut self.color_params,
                                            &mut self.color_revision,
                                            color_can_apply,
                                            &mut self.semantics,
                                        );
                                        if color_out.apply_clicked
                                            && let Some(color) = export_dialog::to_color_dto(Some(
                                                &self.color_params,
                                            ))
                                        {
                                            self.submit_command(ViewerCommand::ApplyColorInPlace {
                                                color,
                                            });
                                        }
                                    },
                                ),
                                "quick_edit" => sidebar_panel(
                                    ui,
                                    SidebarPanelSpec {
                                        id: pid,
                                        title: "Quick Edit",
                                        icon: Some(Icon::Edit),
                                        has_options: false,
                                        pinned: is_pinned,
                                        allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                        floating: false,
                                        max_height_pt,
                                        ..Default::default()
                                    },
                                    &mut collapsed,
                                    can_up,
                                    can_down,
                                    |ui| {
                                        render_quick_edit_panel(
                                            ui,
                                            &mut self.quick_edit_draft,
                                            &QuickEditPanelCtx {
                                                edit: &state.edit,
                                                source_size: edit_source_size(&state),
                                                preview_rendering: self
                                                    .quick_edit_preview
                                                    .is_rendering(),
                                                preview_size: self
                                                    .quick_edit_preview
                                                    .texture_size(),
                                                preview_error: self
                                                    .quick_edit_preview
                                                    .last_error()
                                                    .map(str::to_owned),
                                                single_image_mode: quick_edit_supported(&state),
                                                can_save_in_place: quick_edit_can_save_in_place(
                                                    &state,
                                                ),
                                            },
                                            &mut region_intents,
                                            &mut self.semantics,
                                        );
                                    },
                                ),
                                _ => {
                                    let Some(desc) =
                                        plugin_panels.iter().find(|p| p.unique_id == pid)
                                    else {
                                        continue;
                                    };
                                    let opts_open = self
                                        .plugin_panel_options_open
                                        .as_ref()
                                        .is_some_and(|(id, ..)| id == pid);
                                    sidebar_panel(
                                        ui,
                                        SidebarPanelSpec {
                                            id: pid,
                                            title: &desc.panel.title,
                                            icon: desc
                                                .panel
                                                .icon
                                                .as_deref()
                                                .and_then(Icon::from_token)
                                                .or(Some(Icon::Grid)),
                                            has_options: false,
                                            pinned: is_pinned,
                                            allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                            floating: false,
                                            max_height_pt,
                                            ..Default::default()
                                        },
                                        &mut collapsed,
                                        can_up,
                                        can_down,
                                        |ui| {
                                            render_plugin_panel_contents(
                                                ui,
                                                &state,
                                                desc,
                                                state.plugin_panels.get(pid),
                                                opts_open,
                                                &mut self.semantics,
                                                &mut region_intents,
                                            );
                                        },
                                    )
                                }
                            };

                            self.sidebar_dock.set_collapsed(pid, collapsed);
                            self.sidebar_dock
                                .record_natural_height(pid, outcome.natural_height_pt);
                            panel_rects.push((pid, outcome.response.rect));

                            match pid {
                                "info" => {
                                    self.semantics.record_response(
                                        "info-panel",
                                        "region",
                                        "Info",
                                        &outcome.response,
                                        true,
                                        None,
                                    );
                                }
                                "inspector" => {
                                    self.semantics.record_response(
                                        "inspector-panel",
                                        "region",
                                        "Inspector",
                                        &outcome.response,
                                        true,
                                        Some(format!(
                                            "ppp={:.2}",
                                            scale_state.effective_pixels_per_point
                                        )),
                                    );
                                }
                                "color_adjust" => {
                                    self.semantics.record_response(
                                        "color-panel",
                                        "region",
                                        "Color & Light",
                                        &outcome.response,
                                        true,
                                        Some(if self.color_params.is_identity() {
                                            "identity".to_owned()
                                        } else {
                                            "modified".to_owned()
                                        }),
                                    );
                                }
                                "quick_edit" => {
                                    self.semantics.record_response(
                                        "quick-edit-panel",
                                        "region",
                                        "Quick Edit",
                                        &outcome.response,
                                        true,
                                        Some(if state.edit.is_dirty() {
                                            format!(
                                                "applied={} preview={}",
                                                state.edit.stack.len(),
                                                if self.quick_edit_preview.is_rendering() {
                                                    "rendering".to_owned()
                                                } else {
                                                    format!(
                                                        "ready#{}",
                                                        self.quick_edit_preview.render_count()
                                                    )
                                                }
                                            )
                                        } else {
                                            "idle".to_owned()
                                        }),
                                    );
                                }
                                _ => {
                                    if let Some(desc) =
                                        plugin_panels.iter().find(|p| p.unique_id == pid)
                                    {
                                        self.semantics.record_response(
                                            pid,
                                            "region",
                                            &desc.panel.title,
                                            &outcome.response,
                                            true,
                                            Some(active_job_stage_label(
                                                state.plugin_panels.get(pid),
                                            )),
                                        );
                                    }
                                }
                            }

                            if outcome.close_clicked {
                                match pid {
                                    "info" => intents.push(ViewerUiIntent::ToggleInfo),
                                    "inspector" => intents.push(ViewerUiIntent::ToggleInspector),
                                    "color_adjust" => {
                                        intents.push(ViewerUiIntent::ToggleColorPanel)
                                    }
                                    "quick_edit" => {
                                        intents.push(ViewerUiIntent::ToggleQuickEditPanel)
                                    }
                                    _ => {
                                        intents.push(ViewerUiIntent::TogglePluginPanel(
                                            pid.to_owned(),
                                        ));
                                    }
                                }
                            }
                            if outcome.float_toggle_clicked {
                                self.sidebar_dock.set_floating(pid, true);
                                ctx.request_repaint();
                            }
                            if outcome.pin_clicked {
                                self.sidebar_dock.set_pinned(pid, !is_pinned);
                                ctx.request_repaint();
                            }
                            if outcome.move_delta != 0
                                && self
                                    .sidebar_dock
                                    .move_step(pid, &docked_ids, outcome.move_delta)
                            {
                                ctx.request_repaint();
                            }
                            if pid == "color_adjust"
                                && let Some(r) = outcome.options_rect
                            {
                                self.color_options_btn_rect = Some(r);
                                self.semantics.push(ViewportSemanticNode {
                                    id: "btn-color-options".to_owned(),
                                    role: "button".to_owned(),
                                    label: "Color & Light Options".to_owned(),
                                    rect: Some(r),
                                    enabled: !ui_locked,
                                    selected: self.color_options_open,
                                    visible: true,
                                    value: None,
                                });
                            }
                            if outcome.options_clicked
                                && pid == "color_adjust"
                                && let Some(anchor) = outcome.options_anchor
                            {
                                self.color_options_anchor = anchor;
                                self.color_options_open = !self.color_options_open;
                            }
                            if outcome.header_drag_started {
                                self.sidebar_dock.set_dragging_id(Some(pid));
                            }
                            if outcome.header_drag_stopped
                                && self.sidebar_dock.dragging_id() == Some(pid)
                                && let Some(pos) = ptr_drop_pos
                            {
                                dragged_dropped = Some((pid, pos));
                            }

                            // Resize handle ONLY between adjacent docked panels (lower covers upper).
                            if has_below {
                                let next_pid = docked_ids[idx + 1];
                                let (split_dy, reset_split) = sidebar_splitter_styled(
                                    ui,
                                    &format!("{pid}__{next_pid}"),
                                    SidebarDockStyle::CardTransparent,
                                );
                                if reset_split {
                                    self.sidebar_dock.clear_split_height(pid);
                                    ctx.request_repaint();
                                } else if split_dy.abs() > 0.01 && !collapsed {
                                    let base_h = self
                                        .sidebar_dock
                                        .split_height(pid)
                                        .unwrap_or(outcome.response.rect.height());
                                    let upper_nat = self
                                        .sidebar_dock
                                        .natural_height(pid)
                                        .unwrap_or(outcome.natural_height_pt)
                                        .max(30.0);
                                    let max_allowed =
                                        upper_nat.min((dock_avail_h - 38.0).max(30.0));
                                    self.sidebar_dock.set_split_height(
                                        pid,
                                        (base_h + split_dy).clamp(30.0, max_allowed),
                                    );
                                    ctx.request_repaint();
                                }
                            }
                        }

                        if let Some((drag_id, drop_pos)) = dragged_dropped {
                            self.sidebar_dock.set_dragging_id(None);
                            for (tid, rect) in &panel_rects {
                                if *tid != drag_id && rect.contains(drop_pos) {
                                    let after = drop_pos.y > rect.center().y;
                                    self.sidebar_dock.move_relative(drag_id, tid, after);
                                    ctx.request_repaint();
                                    break;
                                }
                            }
                        }
                    },
                );
                self.semantics.record_response(
                    "viewer-sidebar",
                    "region",
                    "Sidebar",
                    &sb_resp,
                    true,
                    None,
                );
                docked_sidebar_rect = Some(sb_resp.rect);
            }

            // Panels explicitly detached from the sidebar.
            let mut floating_panel_rects: Vec<egui::Rect> = Vec::with_capacity(floating_ids.len());
            if !floating_ids.is_empty() {
                let right_dock_reserve = docked_sidebar_rect
                    .map_or(10.0, |r| (screen_rect.right() - r.left()).max(10.0) + 8.0);
                let constrain_rect = egui::Rect::from_min_max(
                    egui::pos2(screen_rect.left() + 8.0, screen_rect.top() + top_inset),
                    egui::pos2(
                        (screen_rect.right() - right_dock_reserve).max(screen_rect.left() + 260.0),
                        (screen_rect.bottom() - bot_inset)
                            .max(screen_rect.top() + top_inset + 120.0),
                    ),
                );
                let def_w = VIEWER_DEFAULT_SIDEBAR_WIDTH_PT.min(constrain_rect.width().max(268.0));
                let stack_gap = 8.0;
                let slot_h = ((constrain_rect.height()
                    - stack_gap * (floating_ids.len().saturating_sub(1) as f32))
                    / floating_ids.len().max(1) as f32)
                    .max(180.0);
                let mut stack_next_y = constrain_rect.top();

                for &pid in &floating_ids {
                    let mut collapsed = self.sidebar_dock.is_collapsed(pid);
                    let default_x = (constrain_rect.right() - def_w).max(constrain_rect.left());
                    let default_pos = egui::pos2(default_x, stack_next_y);
                    let mut rect_slot = self.sidebar_dock.floating_rect(pid).unwrap_or([
                        default_pos.x,
                        default_pos.y,
                        def_w,
                        0.0,
                    ]);

                    let placement = FloatingPanelPlacement {
                        default_pos,
                        default_width: def_w,
                        min_width: 268.0,
                        max_height: if collapsed {
                            constrain_rect.height().max(180.0)
                        } else {
                            slot_h
                        },
                        constrain_rect,
                    };

                    let outcome: SidebarPanelOutcome = match pid {
                        "info" | "inspector" => floating_panel(
                            &ctx,
                            SidebarPanelSpec {
                                id: pid,
                                title: if pid == "info" { "Info" } else { "Inspector" },
                                icon: Some(if pid == "info" {
                                    Icon::Info
                                } else {
                                    Icon::Search
                                }),
                                has_options: false,
                                allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                floating: true,
                                ..Default::default()
                            },
                            placement,
                            Some(&mut rect_slot),
                            &mut collapsed,
                            |ui| {
                                if pid == "info" {
                                    render_info_body(ui, &state);
                                } else {
                                    render_inspector_body(
                                        ui,
                                        InspectorPanelCtx {
                                            scale: &scale_state,
                                            font_info: &self.active_font,
                                            io_diag: &io_diag,
                                            strip_diag: &strip_diag,
                                            viewport_diag: &prev_viewport_diag,
                                        },
                                        &state,
                                    );
                                }
                            },
                        ),
                        "color_adjust" => floating_panel(
                            &ctx,
                            SidebarPanelSpec {
                                id: pid,
                                title: "Color & Light",
                                icon: Some(Icon::ColorTune),
                                has_options: true,
                                allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                floating: true,
                                ..Default::default()
                            },
                            placement,
                            Some(&mut rect_slot),
                            &mut collapsed,
                            |ui| {
                                let color_can_apply = quick_edit_can_save_in_place(&state);
                                let color_out = render_color_body(
                                    ui,
                                    &mut self.color_params,
                                    &mut self.color_revision,
                                    color_can_apply,
                                    &mut self.semantics,
                                );
                                if color_out.apply_clicked
                                    && let Some(color) =
                                        export_dialog::to_color_dto(Some(&self.color_params))
                                {
                                    self.submit_command(ViewerCommand::ApplyColorInPlace { color });
                                }
                            },
                        ),
                        "quick_edit" => floating_panel(
                            &ctx,
                            SidebarPanelSpec {
                                id: pid,
                                title: "Quick Edit",
                                icon: Some(Icon::Edit),
                                has_options: false,
                                allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                floating: true,
                                ..Default::default()
                            },
                            placement,
                            Some(&mut rect_slot),
                            &mut collapsed,
                            |ui| {
                                let mut draft = self.quick_edit_draft.clone();
                                render_quick_edit_panel(
                                    ui,
                                    &mut draft,
                                    &QuickEditPanelCtx {
                                        edit: &state.edit,
                                        source_size: edit_source_size(&state),
                                        preview_rendering: self.quick_edit_preview.is_rendering(),
                                        preview_size: self.quick_edit_preview.texture_size(),
                                        preview_error: self
                                            .quick_edit_preview
                                            .last_error()
                                            .map(str::to_owned),
                                        single_image_mode: quick_edit_supported(&state),
                                        can_save_in_place: quick_edit_can_save_in_place(&state),
                                    },
                                    &mut region_intents,
                                    &mut self.semantics,
                                );
                                self.quick_edit_draft = draft;
                            },
                        ),
                        _ => {
                            let Some(desc) = plugin_panels.iter().find(|p| p.unique_id == pid)
                            else {
                                continue;
                            };
                            let opts_open = self
                                .plugin_panel_options_open
                                .as_ref()
                                .is_some_and(|(id, ..)| id == pid);
                            floating_panel(
                                &ctx,
                                SidebarPanelSpec {
                                    id: pid,
                                    title: &desc.panel.title,
                                    icon: desc
                                        .panel
                                        .icon
                                        .as_deref()
                                        .and_then(Icon::from_token)
                                        .or(Some(Icon::Grid)),
                                    has_options: false,
                                    allow_floating: VIEWER_ALLOW_FLOATING_PANELS,
                                    floating: true,
                                    ..Default::default()
                                },
                                placement,
                                Some(&mut rect_slot),
                                &mut collapsed,
                                |ui| {
                                    render_plugin_panel_contents(
                                        ui,
                                        &state,
                                        desc,
                                        state.plugin_panels.get(pid),
                                        opts_open,
                                        &mut self.semantics,
                                        &mut region_intents,
                                    );
                                },
                            )
                        }
                    };

                    self.sidebar_dock.set_collapsed(pid, collapsed);
                    self.sidebar_dock
                        .record_natural_height(pid, outcome.natural_height_pt);
                    self.sidebar_dock.set_floating_rect(pid, rect_slot);
                    floating_panel_rects.push(outcome.response.rect);
                    stack_next_y = (outcome.response.rect.bottom() + 8.0)
                        .min((constrain_rect.bottom() - 96.0).max(constrain_rect.top()));

                    match pid {
                        "info" => {
                            self.semantics.record_response(
                                "info-panel",
                                "region",
                                "Info",
                                &outcome.response,
                                true,
                                None,
                            );
                        }
                        "inspector" => {
                            self.semantics.record_response(
                                "inspector-panel",
                                "region",
                                "Inspector",
                                &outcome.response,
                                true,
                                Some(format!("ppp={:.2}", scale_state.effective_pixels_per_point)),
                            );
                        }
                        "color_adjust" => {
                            self.semantics.record_response(
                                "color-panel",
                                "region",
                                "Color & Light",
                                &outcome.response,
                                true,
                                Some(if self.color_params.is_identity() {
                                    "identity".to_owned()
                                } else {
                                    "modified".to_owned()
                                }),
                            );
                        }
                        "quick_edit" => {
                            self.semantics.record_response(
                                "quick-edit-panel",
                                "region",
                                "Quick Edit",
                                &outcome.response,
                                true,
                                Some(if state.edit.is_dirty() {
                                    format!(
                                        "applied={} preview={}",
                                        state.edit.stack.len(),
                                        if self.quick_edit_preview.is_rendering() {
                                            "rendering".to_owned()
                                        } else {
                                            format!(
                                                "ready#{}",
                                                self.quick_edit_preview.render_count()
                                            )
                                        }
                                    )
                                } else {
                                    "idle".to_owned()
                                }),
                            );
                        }
                        _ => {
                            if let Some(desc) = plugin_panels.iter().find(|p| p.unique_id == pid) {
                                self.semantics.record_response(
                                    pid,
                                    "region",
                                    &desc.panel.title,
                                    &outcome.response,
                                    true,
                                    Some(active_job_stage_label(state.plugin_panels.get(pid))),
                                );
                            }
                        }
                    }

                    if outcome.close_clicked {
                        match pid {
                            "info" => intents.push(ViewerUiIntent::ToggleInfo),
                            "inspector" => intents.push(ViewerUiIntent::ToggleInspector),
                            "color_adjust" => intents.push(ViewerUiIntent::ToggleColorPanel),
                            "quick_edit" => intents.push(ViewerUiIntent::ToggleQuickEditPanel),
                            _ => intents.push(ViewerUiIntent::TogglePluginPanel(pid.to_owned())),
                        }
                    }
                    if outcome.float_toggle_clicked {
                        self.sidebar_dock.set_floating(pid, false);
                        ctx.request_repaint();
                    }
                    if pid == "color_adjust"
                        && let Some(r) = outcome.options_rect
                    {
                        self.color_options_btn_rect = Some(r);
                        self.semantics.push(ViewportSemanticNode {
                            id: "btn-color-options".to_owned(),
                            role: "button".to_owned(),
                            label: "Color & Light Options".to_owned(),
                            rect: Some(r),
                            enabled: !ui_locked,
                            selected: self.color_options_open,
                            visible: true,
                            value: None,
                        });
                    }
                    if outcome.options_clicked
                        && pid == "color_adjust"
                        && let Some(anchor) = outcome.options_anchor
                    {
                        self.color_options_anchor = anchor;
                        self.color_options_open = !self.color_options_open;
                    }
                }
            }

            if self.color_options_open && self.show_color_panel {
                let opt_entries = [
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "color-opt-reset",
                        label: "Reset All Adjustments",
                        shortcut: "",
                        icon: Some(Icon::ResetRotate),
                        enabled: !self.color_params.is_identity(),
                        danger: false,
                        active: false,
                    }),
                    PopupMenuEntry::Separator,
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "color-opt-bw",
                        label: "Monochrome Preview (B&W)",
                        shortcut: "",
                        icon: Some(Icon::ColorTune),
                        enabled: true,
                        danger: false,
                        active: (self.color_params.saturation + 100.0).abs() < 1.0,
                    }),
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "color-opt-boost",
                        label: "Quick Vividity Boost",
                        shortcut: "",
                        icon: Some(Icon::ZoomIn),
                        enabled: true,
                        danger: false,
                        active: false,
                    }),
                ];
                let opt_out = popup_menu_with_options(
                    &ctx,
                    "color_panel_options",
                    self.color_options_anchor,
                    &opt_entries,
                    &mut self.color_options_open,
                    PopupMenuOptions {
                        trigger_rect: self.color_options_btn_rect,
                        trailing_check: true,
                        stay_open_ids: &[],
                    },
                );
                for (id, rect) in &opt_out.item_rects {
                    self.semantics.push(ViewportSemanticNode {
                        id: id.clone(),
                        role: "menuitem".to_owned(),
                        label: id.clone(),
                        rect: Some(*rect),
                        enabled: true,
                        selected: false,
                        visible: true,
                        value: None,
                    });
                }
                if let Some(clicked) = opt_out.clicked_id {
                    match clicked.as_str() {
                        "color-opt-reset" => {
                            self.color_params.reset();
                            self.color_revision = self.color_revision.wrapping_add(1);
                        }
                        "color-opt-bw" => {
                            self.color_params.saturation =
                                if (self.color_params.saturation + 100.0).abs() < 1.0 {
                                    0.0
                                } else {
                                    -100.0
                                };
                            self.color_revision = self.color_revision.wrapping_add(1);
                        }
                        "color-opt-boost" => {
                            self.color_params.exposure = 0.25;
                            self.color_params.contrast = 18.0;
                            self.color_params.saturation = 22.0;
                            self.color_revision = self.color_revision.wrapping_add(1);
                        }
                        _ => {}
                    }
                }
            }

            if !region_intents.is_empty() {
                let pending = std::mem::take(&mut region_intents);
                intents.extend(pending);
            }

            // Compute Filmstrip right-edge boundary AFTER both docked and floating sidebars have
            // claimed their geometry so Filmstrip never overlaps or steals space from sidebars.
            let strip_h = f32::from(self.prefs.tile_height_pt.clamp(64, 180));
            let strip_top_reserve = if placement == ToolbarPlacement::Top {
                toolbar_metrics.bar_height
            } else {
                0.0
            };
            let strip_bot_y = (screen_rect.bottom() - bottom_chrome_base).max(screen_rect.top());
            let strip_top_y = (strip_bot_y - strip_h).max(screen_rect.top() + strip_top_reserve);
            let mut filmstrip_right_limit = screen_rect.right();
            if let Some(dock_r) = docked_sidebar_rect {
                filmstrip_right_limit = filmstrip_right_limit.min(dock_r.left());
            }
            for fp_rect in &floating_panel_rects {
                let overlaps_vert = fp_rect.bottom() > strip_top_y && fp_rect.top() < strip_bot_y;
                let on_right_side = fp_rect.center().x >= screen_rect.center().x
                    && fp_rect.left() > screen_rect.left() + 180.0;
                if overlaps_vert && on_right_side {
                    filmstrip_right_limit = filmstrip_right_limit
                        .min((fp_rect.left() - 8.0).max(screen_rect.left() + 180.0));
                }
            }

            // Pinned Filmstrip runs AFTER docked right sidebar so Panel::bottom automatically
            // shrinks to the left of the sidebar instead of stealing its vertical height.
            if self.prefs.show_filmstrip && !filmstrip_overlay {
                render_filmstrip_panel(
                    ui,
                    FilmstripRenderCtx {
                        state: &state,
                        scale: &scale_state,
                        strip_height_pt: self.prefs.tile_height_pt,
                        overlay: false,
                        overlay_rect: None,
                        max_right_x: Some(filmstrip_right_limit),
                        coordinator: &mut self.thumb_coord,
                        tex_cache: &mut self.thumb_textures,
                        view_state: &mut self.filmstrip_view,
                    },
                    &mut self.semantics,
                    &mut intents,
                );
            }

            let overlay_filmstrip_rect =
                (self.prefs.show_filmstrip && filmstrip_overlay).then(|| {
                    let fs_bounds = if placement == ToolbarPlacement::Bottom {
                        egui::Rect::from_min_max(
                            screen_rect.min,
                            egui::Pos2::new(
                                screen_rect.right(),
                                (screen_rect.bottom() - toolbar_metrics.bar_height)
                                    .max(screen_rect.top()),
                            ),
                        )
                    } else {
                        screen_rect
                    };
                    filmstrip_overlay_rect_with_top(
                        fs_bounds,
                        self.prefs.tile_height_pt,
                        true,
                        Some(filmstrip_right_limit),
                        strip_top_reserve,
                    )
                });
            let hud_info_chip = (placement == ToolbarPlacement::Hud
                && self.prefs.toolbar.hud_show_info_chip)
                .then(|| {
                    let name = state
                        .current_path
                        .as_deref()
                        .and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
                        .unwrap_or("No image");
                    format!("{name} · {:.0}%", state.zoom * 100.0)
                });
            let docked_fs_h = if self.prefs.show_filmstrip && !filmstrip_overlay {
                strip_h
            } else {
                0.0
            };
            let plugin_toolbar_items =
                collect_plugin_toolbar_items(&state, &self.open_plugin_panels);
            let tb_layout: ToolbarZoneLayout = compute_toolbar_zone(
                screen_rect,
                toolbar_metrics,
                &self.prefs.toolbar,
                &self.config.quick_actions,
                &plugin_toolbar_items,
                docked_sidebar_rect.map(|r| r.left()),
                overlay_filmstrip_rect.map(|r| r.top()),
                docked_fs_h,
                state.playlist.len() > 1,
                hud_info_chip.as_deref(),
            );
            let overlay_filmstrip_hovered =
                overlay_filmstrip_rect.is_some_and(|r| ptr_pos.is_some_and(|p| r.contains(p)));
            let docked_sidebar_hovered =
                docked_sidebar_rect.is_some_and(|r| ptr_pos.is_some_and(|p| r.contains(p)));
            let panel_hovered = docked_sidebar_hovered || floating_hovered;
            let top_hovered = ptr_pos
                .is_some_and(|p| tb_layout.zone.expand2(egui::vec2(0.0, 4.0)).contains(p))
                && (self.last_top_bar_visible || !panel_hovered);
            let hud_near_anchor = placement == ToolbarPlacement::Hud
                && !panel_hovered
                && hud_pointer_near_anchor(
                    ptr_pos,
                    screen_rect,
                    tb_layout.zone,
                    self.prefs.toolbar.hud_anchor,
                    toolbar_metrics.bar_height,
                );
            let bottom_hovered = bottom_hovered && (self.last_bottom_bar_visible || !panel_hovered);
            let block_canvas_pointer = (self.last_top_bar_visible && top_hovered)
                || (self.last_bottom_bar_visible && bottom_hovered)
                || overlay_filmstrip_hovered
                || floating_hovered
                || self.toolbar_overflow_open
                || self.reader_options_open
                || self.workspace_menu_open
                || self.canvas_context_menu_open
                || self
                    .last_overlay_toolbar_rect
                    .is_some_and(|r| ptr_pos.is_some_and(|p| r.expand(2.0).contains(p)));

            let active_color_lut = if self.color_params.is_identity() {
                None
            } else {
                Some(ColorAdjustLut::from_params(&self.color_params))
            };

            // 3. Central image viewport (always last among Panel layout widgets!)
            let hover_count = if ui_locked {
                0
            } else {
                drop_poll.hovering_count
            };
            let gl_max_tex = ctx.input(|i| i.max_texture_side).clamp(512, 65_536) as u32;
            self.gpu_max_texture_side_slot
                .store(gl_max_tex, Ordering::Relaxed);
            let fit_top_inset_pt = tb_layout.fit_top_inset_pt + 2.0;
            let fit_bottom_inset_pt = if self.prefs.show_filmstrip && !filmstrip_overlay {
                2.0
            } else {
                tb_layout.bottom_chrome_base_pt + 2.0
            };
            let edge_nav_max_bottom_y = match (
                overlay_filmstrip_rect.map(|r| r.top()),
                tb_layout.edge_nav_max_bottom_y,
            ) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let canvas_bg = self
                .prefs
                .resolved_viewport_bg(comp_egui_kit::active_palette(&ctx).bg_canvas);
            let active_tool_opt = resolve_active_region_tool(&state, &self.open_plugin_panels);
            let fit_text_to_box = active_tool_opt
                .as_ref()
                .is_none_or(|tool| tool.fit_text_to_box);
            let stage_out = render_canvas_stage(
                ui,
                CanvasStageCtx {
                    state: &state,
                    active_frame: active_frame.as_ref(),
                    reader_hub: &self.reader_hub,
                    reader_tex_cache: &mut self.reader_tex_cache,
                    manhwa_scroll_to_idx: &mut self.manhwa_scroll_to_idx,
                    hovering_drop_files: hover_count,
                    tex_cache: &mut self.tex_cache,
                    tiled_pool: &mut self.tiled_pool,
                    gl_max_texture_side: gl_max_tex,
                    defer_tile_uploads: actively_resizing,
                    block_canvas_pointer,
                    fit_top_inset_pt,
                    fit_bottom_inset_pt,
                    edge_nav_max_bottom_y,
                    prev_effective_pixel_scale: self.last_effective_pixel_scale,
                    prev_rendered_generation: self.rendered_generation,
                    color_lut: active_color_lut.as_ref(),
                    color_revision: self.color_revision,
                    viewport_bg: canvas_bg,
                    viewport_checkerboard: self.prefs.viewport_bg.is_checkerboard(),
                    aa_filter: self.prefs.anti_aliasing.texture_filter(),
                    quick_edit_preview: &mut self.quick_edit_preview,
                    crop_mode_active: self.show_quick_edit_panel
                        && self.quick_edit_draft.active_tab == QuickEditTab::Crop,
                    active_plugin_tool: active_tool_opt.as_ref().map(|tool| {
                        ActivePluginRegionTool {
                            plugin_id: tool.plugin_id.as_str(),
                            panel_id: tool.panel_id.as_str(),
                            panel_unique_id: tool.panel_unique_id.as_str(),
                            action_id: tool.action_id.as_str(),
                            hook: tool.hook.as_deref(),
                            pointer_mode: tool.pointer_mode,
                            params: &tool.params,
                        }
                    }),
                },
                &mut self.semantics,
                &mut intents,
            );
            if let Some(r) = self
                .semantics
                .nodes()
                .iter()
                .find(|n| n.id == "btn-appearance")
                .and_then(|n| n.rect)
            {
                self.workspace_btn_rect = Some(r);
                self.workspace_menu_anchor = egui::Pos2::new(r.left(), r.bottom() + 4.0);
            }
            if let Some(r) = self
                .semantics
                .nodes()
                .iter()
                .find(|n| n.id == "btn-reader-options")
                .and_then(|n| n.rect)
            {
                self.reader_options_btn_rect = Some(r);
                self.reader_options_anchor = egui::Pos2::new(r.left(), r.bottom() + 4.0);
            }

            // Region overlay: painted above the page texture, never baked into pixels.
            let mut region_layout =
                layout_overlay(&state, stage_out.page_transform.as_ref()).unwrap_or_default();
            if let Some((a, b)) = stage_out.region_drag {
                region_layout.selection = Some(egui::Rect::from_two_pos(a, b));
            }
            let selected_overlay_anchor = if state.region_tool.is_capturing()
                || region_layout.selection.is_some()
                || region_layout.badge.is_some()
                || !region_layout.frames.is_empty()
                || !region_layout.ocr.is_empty()
                || !region_layout.translations.is_empty()
            {
                paint_overlay(
                    ui.painter(),
                    &region_layout,
                    ctx.pixels_per_point(),
                    fit_text_to_box,
                )
            } else {
                None
            };
            self.last_overlay_toolbar_rect = None;
            if !ui_locked
                && let Some(anchor_rect) = selected_overlay_anchor
                && let Some(active_puid) = state
                    .active_region_panel_id
                    .as_ref()
                    .or_else(|| active_tool_opt.as_ref().map(|t| &t.panel_unique_id))
                    .cloned()
                && let Some(panel_state) = state.plugin_panels.get(&active_puid)
                && let Some(selected_entry) = panel_state
                    .selected_region_id
                    .as_deref()
                    .and_then(|rid| panel_state.regions.iter().find(|r| r.region_id == rid))
                && selected_entry.visible
            {
                let catalog_entry = state
                    .plugin_catalog
                    .as_ref()
                    .and_then(|c| c.find(&panel_state.plugin_id));
                let show_translated =
                    catalog_entry.is_some_and(|s| s.param_bool("show_translation_overlay", true));
                let target_lang = catalog_entry
                    .and_then(|s| {
                        s.effective_params()
                            .get("target_language")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "none".to_owned());
                let res_ref = selected_entry.result.as_ref();
                let has_translations = res_ref.is_some_and(|r| !r.translations.is_empty());
                let source_text = res_ref
                    .map(|r| {
                        r.ocr_blocks
                            .iter()
                            .map(|b| b.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let target_text = res_ref
                    .map(|r| {
                        r.translations
                            .iter()
                            .map(|t| t.translated_text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let copy_text = if show_translated && !target_text.trim().is_empty() {
                    target_text.clone()
                } else {
                    source_text.clone()
                };

                let bar_h = 26.0_f32;
                let est_w = 128.0_f32;
                let max_x = (screen_rect.right() - est_w - 4.0).max(screen_rect.left() + 4.0);
                let pos_x = anchor_rect.left().clamp(screen_rect.left() + 4.0, max_x);
                let pos_y = (anchor_rect.top() - bar_h - 4.0).max(screen_rect.top() + 4.0);

                let pal = comp_egui_kit::active_palette(&ctx);
                let area_resp = egui::Area::new(egui::Id::unique("ocr_overlay_mini_toolbar"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(pos_x, pos_y))
                    .show(&ctx, |ui| {
                        egui::Frame::NONE
                            .fill(pal.bg_elevated)
                            .stroke(egui::Stroke::new(1.0, pal.border_strong))
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(4, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    let btn_side = 20.0;
                                    let rid = selected_entry.region_id.clone();

                                    if comp_egui_kit::toolbar_icon_button(
                                        ui,
                                        comp_egui_kit::Icon::Refresh,
                                        false,
                                        true,
                                        "Retry OCR / Translate",
                                        btn_side,
                                    )
                                    .clicked()
                                    {
                                        intents.push(ViewerUiIntent::RetryPluginRegion {
                                            panel_unique_id: active_puid.clone(),
                                            region_id: Some(rid.clone()),
                                        });
                                    }

                                    if comp_egui_kit::toolbar_icon_button(
                                        ui,
                                        comp_egui_kit::Icon::Text,
                                        target_lang != "none",
                                        true,
                                        if target_lang == "none" {
                                            "Translate region (enable VI)"
                                        } else {
                                            "Re-translate region"
                                        },
                                        btn_side,
                                    )
                                    .clicked()
                                    {
                                        if target_lang == "none" {
                                            let mut params = std::collections::BTreeMap::new();
                                            params.insert(
                                                "target_language".to_owned(),
                                                serde_json::json!("vi"),
                                            );
                                            params.insert(
                                                "show_translation_overlay".to_owned(),
                                                serde_json::json!(true),
                                            );
                                            intents.push(ViewerUiIntent::UpdatePluginParams {
                                                plugin_id: panel_state.plugin_id.clone(),
                                                params,
                                                cancel_active: false,
                                            });
                                        }
                                        intents.push(ViewerUiIntent::RetryPluginRegion {
                                            panel_unique_id: active_puid.clone(),
                                            region_id: Some(rid.clone()),
                                        });
                                    }

                                    if comp_egui_kit::toolbar_icon_button(
                                        ui,
                                        comp_egui_kit::Icon::SwapColors,
                                        show_translated && has_translations,
                                        has_translations,
                                        "Toggle Original / Translated",
                                        btn_side,
                                    )
                                    .clicked()
                                        && has_translations
                                    {
                                        let mut params = std::collections::BTreeMap::new();
                                        params.insert(
                                            "show_translation_overlay".to_owned(),
                                            serde_json::json!(!show_translated),
                                        );
                                        params.insert(
                                            "show_ocr_overlay".to_owned(),
                                            serde_json::json!(true),
                                        );
                                        intents.push(ViewerUiIntent::UpdatePluginParams {
                                            plugin_id: panel_state.plugin_id.clone(),
                                            params,
                                            cancel_active: false,
                                        });
                                    }

                                    let can_copy = !copy_text.trim().is_empty();
                                    if comp_egui_kit::toolbar_icon_button(
                                        ui,
                                        comp_egui_kit::Icon::Copy,
                                        false,
                                        can_copy,
                                        "Copy text",
                                        btn_side,
                                    )
                                    .clicked()
                                        && can_copy
                                    {
                                        intents.push(ViewerUiIntent::CopyText(copy_text));
                                    }

                                    if comp_egui_kit::toolbar_icon_button(
                                        ui,
                                        comp_egui_kit::Icon::Trash,
                                        false,
                                        true,
                                        "Delete region",
                                        btn_side,
                                    )
                                    .clicked()
                                    {
                                        intents.push(ViewerUiIntent::Domain(
                                            ViewerCommand::RemovePluginRegion {
                                                panel_unique_id: active_puid.clone(),
                                                region_id: rid,
                                            },
                                        ));
                                    }
                                });
                            });
                    });
                self.last_overlay_toolbar_rect = Some(area_resp.response.rect);
            }
            if self.show_quick_edit_panel
                && self.quick_edit_draft.crop.enabled
                && let Some(mapper) = stage_out.page_transform.as_ref()
                && let Some(image_rect) = stage_out.active_image_rect
            {
                let cur_crop_rect = mapper.source_rect_to_canvas(SourceRegion {
                    x: self.quick_edit_draft.crop.x,
                    y: self.quick_edit_draft.crop.y,
                    width: self.quick_edit_draft.crop.width,
                    height: self.quick_edit_draft.crop.height,
                });
                if let Some((origin, current, just_started)) = stage_out.crop_drag {
                    if just_started || self.crop_drag_session.is_none() {
                        let mode = hit_test_crop_handle(
                            cur_crop_rect,
                            origin,
                            self.quick_edit_draft.crop.is_modified(),
                        );
                        self.crop_drag_session = Some((mode, cur_crop_rect));
                    }
                    if let Some((mode, start_rect)) = self.crop_drag_session {
                        ctx.set_cursor_icon(mode.cursor_icon(true));
                        if let Some(new_rect) =
                            apply_crop_canvas_drag(mode, start_rect, image_rect, origin, current)
                        {
                            let src_reg = mapper.canvas_rect_to_source(new_rect.min, new_rect.max);
                            if src_reg.width >= 0.01 && src_reg.height >= 0.01 {
                                self.quick_edit_draft.crop.x = src_reg.x;
                                self.quick_edit_draft.crop.y = src_reg.y;
                                self.quick_edit_draft.crop.width = src_reg.width;
                                self.quick_edit_draft.crop.height = src_reg.height;
                                self.quick_edit_draft
                                    .crop
                                    .sync_binding(edit_source_size(&state));
                            }
                        }
                    }
                } else {
                    self.crop_drag_session = None;
                    if let Some(hpos) = stage_out.crop_hover_pos {
                        let mode = hit_test_crop_handle(
                            cur_crop_rect,
                            hpos,
                            self.quick_edit_draft.crop.is_modified(),
                        );
                        ctx.set_cursor_icon(mode.cursor_icon(false));
                    }
                }
                let crop_rect = mapper.source_rect_to_canvas(SourceRegion {
                    x: self.quick_edit_draft.crop.x,
                    y: self.quick_edit_draft.crop.y,
                    width: self.quick_edit_draft.crop.width,
                    height: self.quick_edit_draft.crop.height,
                });
                paint_crop_overlay(
                    ui.painter(),
                    image_rect,
                    crop_rect,
                    edit_source_size(&state),
                    &self.quick_edit_draft.crop,
                    comp_egui_kit::active_palette(&ctx).accent,
                );
            } else {
                self.crop_drag_session = None;
            }
            // Click a region overlay frame/box on canvas to select its region in the owning plugin panel.
            if let Some(active_puid) = state
                .active_region_panel_id
                .as_ref()
                .or_else(|| active_tool_opt.as_ref().map(|t| &t.panel_unique_id))
                .cloned()
                && state
                    .plugin_panels
                    .get(&active_puid)
                    .is_some_and(|p| !p.regions.is_empty())
                && !ui_locked
                && !block_canvas_pointer
                && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
                && ctx.input(|i| i.pointer.primary_clicked())
                && let Some(rid) = hit_test_region_id(&region_layout, pos)
            {
                intents.push(ViewerUiIntent::Domain(ViewerCommand::SelectPluginRegion {
                    panel_unique_id: active_puid.clone(),
                    region_id: rid.to_owned(),
                }));
                if !self.open_plugin_panels.iter().any(|p| p == &active_puid) {
                    intents.push(ViewerUiIntent::TogglePluginPanel(active_puid));
                }
            }

            self.rendered_generation = stage_out.painted_generation;
            if let Some(ViewerCommand::InvokePluginAction { request }) =
                intents.iter().rev().find_map(|intent| match intent {
                    ViewerUiIntent::Domain(cmd @ ViewerCommand::InvokePluginAction { .. }) => {
                        Some(cmd.clone())
                    }
                    _ => None,
                })
                && let Some(region) = request.region.as_ref()
                && let Some(panel_id) = request.panel_id.as_deref()
            {
                self.last_plugin_region = Some((
                    viewer_protocol::plugin_contrib_id(&request.plugin_id, panel_id),
                    RegionSelection::from_wire(region),
                ));
            }
            self.last_pending_more_tiles = stage_out.pending_more_tiles;
            self.last_effective_pixel_scale = stage_out.effective_pixel_scale;
            let mut vp_diag = stage_out.diagnostics;
            vp_diag.ui_frames_rendered = self.frame_id + 1;
            if let Ok(mut guard) = self.viewport_diag_slot.write() {
                *guard = vp_diag;
            }

            // 4. Auto-hiding Toolbar (Top / Bottom / Floating HUD) & Status Bar (bottom):
            //    - Manhwa (Vertical): scroll-direction-aware headroom (scroll down hides, scroll up reveals),
            //      plus hover/popup/dialog overrides (HUD mode follows its own AutoHide/Always policy).
            //    - Single & Dual: visible when unobstructed, auto-hide when zoomed/panned image reaches edge.
            let (img_overlaps_top, img_overlaps_bot) =
                stage_out.active_image_rect.map_or((false, false), |img_r| {
                    let top_check = match placement {
                        ToolbarPlacement::Bottom => status_zone.union(tb_layout.zone),
                        _ => tb_layout.zone,
                    };
                    let bot_check = match placement {
                        ToolbarPlacement::Bottom => status_zone.union(tb_layout.zone),
                        _ => status_zone,
                    };
                    compute_top_bottom_bar_overlap(img_r, top_check, bot_check)
                });
            let bar_popups_open = self.toolbar_overflow_open
                || self.reader_options_open
                || self.workspace_menu_open
                || self.canvas_context_menu_open
                || any_dialog_open;
            let bar_forced_open = top_hovered || bar_popups_open;

            let hud_visible = if placement == ToolbarPlacement::Hud {
                match self.prefs.toolbar.hud_visibility {
                    HudVisibility::Always => true,
                    HudVisibility::AutoHide => {
                        if hud_near_anchor {
                            self.hud_reveal_until = None;
                        }
                        let now = Instant::now();
                        let reveal_active = match self.hud_reveal_until {
                            Some(dl) if now < dl => {
                                if !hud_near_anchor {
                                    ctx.request_repaint_after(dl.saturating_duration_since(now));
                                }
                                true
                            }
                            Some(_) => {
                                self.hud_reveal_until = None;
                                false
                            }
                            None => false,
                        };
                        hud_near_anchor || bar_popups_open || reveal_active
                    }
                }
            } else {
                self.hud_reveal_until = None;
                false
            };

            let (top_visible, bottom_visible) = if state.view_mode == ViewerViewMode::Vertical {
                let manhwa_revealed = stage_out.manhwa_scroll.is_none_or(|metrics| {
                    self.manhwa_headroom.update(state.collection_epoch, metrics)
                });
                let top_vis = match placement {
                    ToolbarPlacement::Hud => hud_visible,
                    ToolbarPlacement::Top | ToolbarPlacement::Bottom => {
                        manhwa_revealed || bar_forced_open
                    }
                };
                let bot_vis = self.prefs.show_filmstrip
                    || manhwa_revealed
                    || bottom_hovered
                    || (placement == ToolbarPlacement::Bottom && top_hovered)
                    || any_dialog_open;
                (top_vis, bot_vis)
            } else {
                self.manhwa_headroom.reset();
                let top_vis = match placement {
                    ToolbarPlacement::Hud => hud_visible,
                    ToolbarPlacement::Top => !img_overlaps_top || bar_forced_open,
                    ToolbarPlacement::Bottom => !img_overlaps_bot || bar_forced_open,
                };
                let bot_vis = self.prefs.show_filmstrip
                    || !img_overlaps_bot
                    || bottom_hovered
                    || (placement == ToolbarPlacement::Bottom && (top_hovered || bar_popups_open));
                (top_vis, bot_vis)
            };
            if top_visible != self.last_top_bar_visible
                || bottom_visible != self.last_bottom_bar_visible
            {
                ctx.request_repaint();
            }
            self.last_top_bar_visible = top_visible;
            self.last_bottom_bar_visible = bottom_visible;

            if self.prefs.show_filmstrip && filmstrip_overlay {
                render_filmstrip_panel(
                    ui,
                    FilmstripRenderCtx {
                        state: &state,
                        scale: &scale_state,
                        strip_height_pt: self.prefs.tile_height_pt,
                        overlay: true,
                        overlay_rect: overlay_filmstrip_rect,
                        max_right_x: Some(filmstrip_right_limit),
                        coordinator: &mut self.thumb_coord,
                        tex_cache: &mut self.thumb_textures,
                        view_state: &mut self.filmstrip_view,
                    },
                    &mut self.semantics,
                    &mut intents,
                );
            }

            render_top_bar(
                ui,
                &state,
                &self.prefs,
                &self.config.quick_actions,
                &plugin_toolbar_items,
                self.show_color_panel,
                self.reader_options_open,
                self.workspace_menu_open,
                is_fullscreen_now,
                any_dialog_open,
                self.last_effective_pixel_scale,
                toolbar_metrics,
                tb_layout.zone,
                top_visible,
                hud_info_chip.as_deref(),
                &mut self.toolbar_overflow_open,
                &mut self.semantics,
                &mut intents,
            );
            if let Some(r) = self
                .semantics
                .nodes()
                .iter()
                .find(|n| n.id == "btn-appearance")
                .and_then(|n| n.rect)
            {
                self.workspace_btn_rect = Some(r);
                self.workspace_menu_anchor = egui::Pos2::new(r.left(), r.bottom() + 4.0);
            }
            if let Some(r) = self
                .semantics
                .nodes()
                .iter()
                .find(|n| n.id == "btn-reader-options")
                .and_then(|n| n.rect)
            {
                self.reader_options_btn_rect = Some(r);
                self.reader_options_anchor = egui::Pos2::new(r.left(), r.bottom() + 4.0);
            }
            let notice_txt = self.status_notice.as_ref().map(|(s, _)| s.as_str());
            render_status_bar(
                ui,
                &state,
                &scale_state,
                self.last_effective_pixel_scale,
                notice_txt,
                status_zone,
                bottom_visible,
                &mut self.semantics,
            );

            if let Some((opt_puid, opt_anchor, opt_trigger_rect)) =
                self.plugin_panel_options_open.clone()
                && !any_dialog_open
            {
                if let Some(desc) = plugin_panels.iter().find(|p| p.unique_id == opt_puid) {
                    let mut open_flag = true;
                    render_plugin_options_popover(
                        &ctx,
                        PluginOptionsPopoverCtx {
                            state: &state,
                            desc,
                            anchor: opt_anchor,
                            trigger_rect: Some(opt_trigger_rect),
                            open_panels: &self.open_plugin_panels,
                            open: &mut open_flag,
                            semantics: &mut self.semantics,
                            intents: &mut intents,
                        },
                    );
                    if !open_flag {
                        self.plugin_panel_options_open = None;
                    }
                } else {
                    self.plugin_panel_options_open = None;
                }
            }

            if self.reader_options_open && !any_dialog_open {
                if state.plugin_catalog.is_none() {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::PluginList {
                        refresh: false,
                    }));
                }
                let base_r = [
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-rtl",
                        label: "Manga Direction: Right-to-Left (RTL)",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manga_rtl,
                    }),
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-cover",
                        label: "Dual View: Separate Cover Page",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manga_cover_separate,
                    }),
                    PopupMenuEntry::Separator,
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-gap-0",
                        label: "Page Gap: None (0 px)",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manga_page_gap_pt == 0,
                    }),
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-gap-8",
                        label: "Page Gap: Normal (8 px)",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manga_page_gap_pt == 8,
                    }),
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-gap-16",
                        label: "Page Gap: Wide (16 px)",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manga_page_gap_pt == 16,
                    }),
                    PopupMenuEntry::Separator,
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-mw-auto",
                        label: "Manhwa Column: Auto",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manhwa_fit_mode == ManhwaFitMode::Auto,
                    }),
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-mw-width",
                        label: "Manhwa Column: Fit Width",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manhwa_fit_mode == ManhwaFitMode::Width,
                    }),
                    PopupMenuEntry::Item(PopupMenuItem {
                        id: "ro-mw-orig",
                        label: "Manhwa Column: Original (1:1)",
                        shortcut: "",
                        icon: None,
                        enabled: true,
                        danger: false,
                        active: state.manhwa_fit_mode == ManhwaFitMode::Original,
                    }),
                ];
                let mut r_entries: Vec<OwnedPopupMenuEntry> =
                    base_r.iter().map(OwnedPopupMenuEntry::from).collect();
                let plugin_ro = collect_plugin_options_menus(
                    &state,
                    &fw_protocol::plugin::PluginOptionsSurface::ReaderOptions,
                    &self.open_plugin_panels,
                );
                if !plugin_ro.is_empty() {
                    r_entries.push(OwnedPopupMenuEntry::Separator);
                    for item in &plugin_ro {
                        let mut row = OwnedPopupMenuItem::new(&item.unique_id, &item.spec.label)
                            .with_enabled(item.enabled)
                            .with_danger(item.spec.danger)
                            .with_active(item.active);
                        if let Some(sc) = &item.spec.shortcut {
                            row = row.with_shortcut(sc);
                        }
                        row.icon = item.spec.icon.as_deref().and_then(Icon::from_token);
                        r_entries.push(OwnedPopupMenuEntry::item(row));
                    }
                }
                let r_out = owned_popup_menu_with_options(
                    &ctx,
                    "viewer_reader_options",
                    self.reader_options_anchor,
                    &r_entries,
                    &mut self.reader_options_open,
                    PopupMenuOptions {
                        trigger_rect: self.reader_options_btn_rect,
                        trailing_check: true,
                        stay_open_ids: &[],
                    },
                );
                if let Some(clicked) = r_out.clicked_id {
                    if let Some(item) = plugin_ro.iter().find(|i| i.unique_id == clicked)
                        && let Some(intent) = options_item_to_intent(&state, item)
                    {
                        intents.push(intent);
                    } else {
                        let cmd = match clicked.as_str() {
                            "ro-rtl" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: Some(!state.manga_rtl),
                                manga_cover_separate: None,
                                manga_page_gap_pt: None,
                                manhwa_fit_mode: None,
                            }),
                            "ro-cover" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: Some(!state.manga_cover_separate),
                                manga_page_gap_pt: None,
                                manhwa_fit_mode: None,
                            }),
                            "ro-gap-0" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: None,
                                manga_page_gap_pt: Some(0),
                                manhwa_fit_mode: None,
                            }),
                            "ro-gap-8" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: None,
                                manga_page_gap_pt: Some(8),
                                manhwa_fit_mode: None,
                            }),
                            "ro-gap-16" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: None,
                                manga_page_gap_pt: Some(16),
                                manhwa_fit_mode: None,
                            }),
                            "ro-mw-auto" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: None,
                                manga_page_gap_pt: None,
                                manhwa_fit_mode: Some(ManhwaFitMode::Auto),
                            }),
                            "ro-mw-width" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: None,
                                manga_page_gap_pt: None,
                                manhwa_fit_mode: Some(ManhwaFitMode::Width),
                            }),
                            "ro-mw-orig" => Some(ViewerCommand::SetReaderOptions {
                                manga_rtl: None,
                                manga_cover_separate: None,
                                manga_page_gap_pt: None,
                                manhwa_fit_mode: Some(ManhwaFitMode::Original),
                            }),
                            _ => None,
                        };
                        if let Some(c) = cmd {
                            intents.push(ViewerUiIntent::Domain(c));
                        }
                    }
                }
            }

            if self.workspace_menu_open && !any_dialog_open {
                if state.plugin_catalog.is_none() {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::PluginList {
                        refresh: false,
                    }));
                }
                let theme_modes = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];
                let theme_segs = [
                    SegmentOption {
                        id: "ws-theme-dark",
                        label: "Dark",
                        icon: None,
                        tooltip: "Switch to Dark theme",
                    },
                    SegmentOption {
                        id: "ws-theme-light",
                        label: "Light",
                        icon: None,
                        tooltip: "Switch to Light theme",
                    },
                    SegmentOption {
                        id: "ws-theme-system",
                        label: "System",
                        icon: None,
                        tooltip: "Follow OS theme",
                    },
                ];
                let theme_sel = theme_modes
                    .iter()
                    .position(|&m| m == self.prefs.theme_mode)
                    .unwrap_or(0);
                let ws_specs: [(&'static str, &'static str, &'static str, Icon, bool); 8] = [
                    (
                        "ws-panel-info",
                        "Info",
                        "I",
                        Icon::Info,
                        self.prefs.show_info,
                    ),
                    (
                        "ws-panel-inspector",
                        "Inspector",
                        "N",
                        Icon::Search,
                        self.prefs.show_inspector,
                    ),
                    (
                        "ws-panel-color",
                        "Color & Light",
                        "A",
                        Icon::ColorTune,
                        self.show_color_panel,
                    ),
                    (
                        "ws-panel-quick-edit",
                        "Quick Edit",
                        "Q",
                        Icon::Edit,
                        self.show_quick_edit_panel,
                    ),
                    (
                        "ws-export",
                        "Export / Print…",
                        "Ctrl+Shift+E",
                        Icon::Print,
                        false,
                    ),
                    (
                        "ws-panel-filmstrip",
                        "Thumbnail Filmstrip",
                        "F",
                        Icon::Filmstrip,
                        self.prefs.show_filmstrip,
                    ),
                    (
                        "ws-reset-layout",
                        "Reset Panel Layout",
                        "",
                        Icon::Refresh,
                        false,
                    ),
                    (
                        "ws-open-settings",
                        "Settings…",
                        "Ctrl+,",
                        Icon::Settings,
                        false,
                    ),
                ];
                let ws_item = |idx: usize| -> OwnedPopupMenuEntry {
                    let (id, label, shortcut, icon, active) = ws_specs[idx];
                    OwnedPopupMenuEntry::item(
                        OwnedPopupMenuItem::new(id, label)
                            .with_shortcut(shortcut)
                            .with_icon(Some(icon))
                            .with_active(active),
                    )
                };
                let ws_more_tools = vec![
                    OwnedPopupMenuEntry::item(
                        OwnedPopupMenuItem::new("ws-more-edit", "Open in Image Editor")
                            .with_shortcut("E")
                            .with_icon(Some(Icon::Edit))
                            .with_enabled(state.current_path.is_some()),
                    ),
                    OwnedPopupMenuEntry::item(
                        OwnedPopupMenuItem::new("ws-more-open-with", "Open With…")
                            .with_icon(Some(Icon::ExternalOpen))
                            .with_enabled(state.current_path.is_some()),
                    ),
                    OwnedPopupMenuEntry::Separator,
                    OwnedPopupMenuEntry::item(
                        OwnedPopupMenuItem::new("ws-more-fullscreen", "Toggle Fullscreen")
                            .with_shortcut("F11")
                            .with_icon(Some(if is_fullscreen_now {
                                Icon::FullscreenExit
                            } else {
                                Icon::Fullscreen
                            }))
                            .with_active(is_fullscreen_now),
                    ),
                    OwnedPopupMenuEntry::item(
                        OwnedPopupMenuItem::new("ws-more-back-manager", "Back to Manager")
                            .with_icon(Some(Icon::Folder)),
                    ),
                ];
                let plugin_ws_opts = collect_plugin_options_menus(
                    &state,
                    &fw_protocol::plugin::PluginOptionsSurface::WorkspaceMenu,
                    &self.open_plugin_panels,
                );
                let mut ws_entries: Vec<OwnedPopupMenuEntry> = vec![
                    OwnedPopupMenuEntry::Segmented {
                        items: theme_segs
                            .iter()
                            .map(|s| comp_egui_kit::OwnedSegmentOption {
                                id: s.id.to_owned(),
                                label: s.label.to_owned(),
                                icon: s.icon,
                                tooltip: s.tooltip.to_owned(),
                            })
                            .collect(),
                        selected: theme_sel,
                    },
                    OwnedPopupMenuEntry::Separator,
                    // Panels (multi-select toggles).
                    ws_item(0),
                    ws_item(1),
                    ws_item(2),
                    ws_item(3),
                ];
                let mut dynamic_panel_meta: Vec<(String, String, bool)> = Vec::new();
                for desc in &plugin_panels {
                    let is_open = self
                        .open_plugin_panels
                        .iter()
                        .any(|open| open == &desc.unique_id);
                    let item_id = format!("ws-plugin-panel:{}", desc.unique_id);
                    let shortcut =
                        desc.summary
                            .contributions
                            .quick_actions
                            .iter()
                            .find_map(|qa| match &qa.trigger {
                                fw_protocol::plugin::PluginActionTrigger::TogglePanel {
                                    panel_id,
                                } if panel_id == &desc.panel.id => qa.shortcut.as_deref(),
                                _ => None,
                            })
                            .unwrap_or("");
                    let icon = desc
                        .panel
                        .icon
                        .as_deref()
                        .and_then(Icon::from_token)
                        .unwrap_or(Icon::Grid);
                    ws_entries.push(OwnedPopupMenuEntry::item(
                        OwnedPopupMenuItem::new(&item_id, &desc.panel.title)
                            .with_shortcut(shortcut)
                            .with_icon(Some(icon))
                            .with_active(is_open),
                    ));
                    dynamic_panel_meta.push((item_id, desc.unique_id.clone(), is_open));
                }
                for opt in &plugin_ws_opts {
                    if opt.spec.separator_before {
                        ws_entries.push(OwnedPopupMenuEntry::Separator);
                    }
                    let mut row = OwnedPopupMenuItem::new(&opt.unique_id, &opt.spec.label)
                        .with_enabled(opt.enabled)
                        .with_danger(opt.spec.danger)
                        .with_active(opt.active);
                    if let Some(sc) = &opt.spec.shortcut {
                        row = row.with_shortcut(sc);
                    }
                    row.icon = opt.spec.icon.as_deref().and_then(Icon::from_token);
                    ws_entries.push(OwnedPopupMenuEntry::item(row));
                }
                ws_entries.push(OwnedPopupMenuEntry::Separator);
                ws_entries.push(ws_item(4));
                ws_entries.push(OwnedPopupMenuEntry::Separator);
                ws_entries.push(ws_item(5));
                ws_entries.push(ws_item(6));
                ws_entries.push(OwnedPopupMenuEntry::submenu(
                    "ws-more-tools",
                    "More Tools",
                    Some(Icon::Settings),
                    true,
                    ws_more_tools,
                ));
                ws_entries.push(OwnedPopupMenuEntry::Separator);
                ws_entries.push(ws_item(7));

                let ws_out = owned_popup_menu_with_options(
                    &ctx,
                    "viewer_workspace_popup",
                    self.workspace_menu_anchor,
                    &ws_entries,
                    &mut self.workspace_menu_open,
                    PopupMenuOptions {
                        trigger_rect: self.workspace_btn_rect,
                        trailing_check: true,
                        stay_open_ids: &[],
                    },
                );
                for (id, rect) in &ws_out.item_rects {
                    if let Some(&(_, label, _, _, active)) =
                        ws_specs.iter().find(|&&(sid, ..)| sid == id)
                    {
                        self.semantics.push(ViewportSemanticNode {
                            id: id.clone(),
                            role: "menuitem".to_owned(),
                            label: label.to_owned(),
                            rect: Some(*rect),
                            enabled: true,
                            selected: active,
                            visible: true,
                            value: None,
                        });
                    } else if let Some((_, puid, active)) =
                        dynamic_panel_meta.iter().find(|(sid, ..)| sid == id)
                        && let Some(desc) = plugin_panels.iter().find(|p| &p.unique_id == puid)
                    {
                        self.semantics.push(ViewportSemanticNode {
                            id: id.clone(),
                            role: "menuitem".to_owned(),
                            label: desc.panel.title.clone(),
                            rect: Some(*rect),
                            enabled: true,
                            selected: *active,
                            visible: true,
                            value: None,
                        });
                    } else if let Some((s_idx, seg)) = theme_segs
                        .iter()
                        .enumerate()
                        .find(|(_, s)| s.id == id.as_str())
                    {
                        self.semantics.push(ViewportSemanticNode {
                            id: id.clone(),
                            role: "menuitem".to_owned(),
                            label: seg.label.to_owned(),
                            rect: Some(*rect),
                            enabled: true,
                            selected: s_idx == theme_sel,
                            visible: true,
                            value: None,
                        });
                    }
                }
                if let Some(clicked) = ws_out.clicked_id {
                    if let Some(puid) = clicked.strip_prefix("ws-plugin-panel:") {
                        intents.push(ViewerUiIntent::TogglePluginPanel(puid.to_owned()));
                    } else if let Some(opt) = plugin_ws_opts.iter().find(|i| i.unique_id == clicked)
                        && let Some(intent) = options_item_to_intent(&state, opt)
                    {
                        intents.push(intent);
                    } else {
                        match clicked.as_str() {
                            "ws-theme-dark" => {
                                intents.push(ViewerUiIntent::SetThemeMode(ThemeMode::Dark))
                            }
                            "ws-theme-light" => {
                                intents.push(ViewerUiIntent::SetThemeMode(ThemeMode::Light))
                            }
                            "ws-theme-system" => {
                                intents.push(ViewerUiIntent::SetThemeMode(ThemeMode::System))
                            }
                            "ws-panel-info" => intents.push(ViewerUiIntent::ToggleInfo),
                            "ws-panel-inspector" => intents.push(ViewerUiIntent::ToggleInspector),
                            "ws-panel-color" => intents.push(ViewerUiIntent::ToggleColorPanel),
                            "ws-panel-quick-edit" => {
                                intents.push(ViewerUiIntent::ToggleQuickEditPanel)
                            }
                            "ws-export" => intents.push(ViewerUiIntent::OpenExportDialog),
                            "ws-panel-filmstrip" => intents.push(ViewerUiIntent::ToggleFilmstrip),
                            "ws-reset-layout" => intents.push(ViewerUiIntent::ResetLayoutRequested),
                            "ws-more-edit" => intents.push(ViewerUiIntent::EditImageRequested),
                            "ws-more-open-with" => {
                                intents.push(ViewerUiIntent::OpenWithDialogRequested)
                            }
                            "ws-more-fullscreen" => intents.push(ViewerUiIntent::ToggleFullscreen),
                            "ws-more-back-manager" => {
                                intents.push(ViewerUiIntent::BackToManagerRequested)
                            }
                            "ws-open-settings" => intents.push(ViewerUiIntent::ToggleAppearance),
                            _ => {}
                        }
                    }
                }
            }
        });

        // Shared Canvas Right-Click Context Menu
        if self.canvas_context_menu_open && !ui_locked {
            if state.plugin_catalog.is_none() {
                intents.push(ViewerUiIntent::Domain(ViewerCommand::PluginList {
                    refresh: false,
                }));
            }
            let ctx_path = self.context_or_active_path();
            let has_path = ctx_path.is_some();
            let is_virtual = ctx_path.as_deref().is_some_and(VirtualEntryRef::is_virtual);
            let file_ops_enabled = has_path && !is_virtual;
            let has_frame = self
                .context_target_item_id
                .and_then(|tid| self.reader_hub.get_frame(state.collection_epoch, tid))
                .is_some()
                || active_frame.is_some();
            let plugin_ctx_items = collect_plugin_context_menus(&state, &self.open_plugin_panels);
            let plugin_sections = build_viewer_plugin_context_menu_sections(&plugin_ctx_items);
            let more_tools_items = vec![
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-more-quick-edit", "Quick Edit")
                        .with_shortcut("Q")
                        .with_icon(Some(Icon::Edit))
                        .with_enabled(has_path)
                        .with_active(self.show_quick_edit_panel),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-more-color", "Color & Light")
                        .with_shortcut("A")
                        .with_icon(Some(Icon::ColorTune))
                        .with_active(self.show_color_panel),
                ),
                OwnedPopupMenuEntry::Separator,
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-more-export", "Export / Print…")
                        .with_shortcut("Ctrl+Shift+E")
                        .with_icon(Some(Icon::Print))
                        .with_enabled(has_path),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-more-print", "Print…")
                        .with_shortcut("Ctrl+P")
                        .with_icon(Some(Icon::Print))
                        .with_enabled(has_path),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-more-open-folder", "Open Folder…")
                        .with_shortcut("Ctrl+Shift+O")
                        .with_icon(Some(Icon::FolderOpen)),
                ),
            ];

            let mut ctx_entries = vec![
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-open", "Open...")
                        .with_shortcut("Ctrl+O")
                        .with_icon(Some(Icon::ImageFile)),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-edit", "Edit Image")
                        .with_shortcut("E")
                        .with_icon(Some(Icon::Edit))
                        .with_enabled(has_path),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-open-with", "Open With...")
                        .with_icon(Some(Icon::ExternalOpen))
                        .with_enabled(has_path),
                ),
                OwnedPopupMenuEntry::submenu(
                    "ctx-more-tools",
                    "More Tools",
                    Some(Icon::Settings),
                    true,
                    more_tools_items,
                ),
            ];
            if !plugin_sections.quick_actions.is_empty()
                || plugin_sections.plugins_submenu.is_some()
            {
                ctx_entries.push(OwnedPopupMenuEntry::Separator);
                ctx_entries.extend(plugin_sections.quick_actions);
                if let Some(plugins_sub) = plugin_sections.plugins_submenu {
                    ctx_entries.push(plugins_sub);
                }
            }
            ctx_entries.extend([
                OwnedPopupMenuEntry::Separator,
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-copy-image", "Copy Image Content")
                        .with_shortcut("Ctrl+C")
                        .with_icon(Some(Icon::Copy))
                        .with_enabled(has_frame),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-copy-path", "Copy Path")
                        .with_shortcut("Ctrl+Shift+C")
                        .with_icon(Some(Icon::CopyPath))
                        .with_enabled(has_path),
                ),
                OwnedPopupMenuEntry::Separator,
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-copy-to", "Copy To...")
                        .with_icon(Some(Icon::CopyTo))
                        .with_enabled(file_ops_enabled),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-move-to", "Move To...")
                        .with_icon(Some(Icon::MoveTo))
                        .with_enabled(file_ops_enabled),
                ),
                OwnedPopupMenuEntry::Separator,
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-trash", "Move to Trash")
                        .with_shortcut("Del")
                        .with_icon(Some(Icon::Trash))
                        .with_enabled(file_ops_enabled),
                ),
                OwnedPopupMenuEntry::item(
                    OwnedPopupMenuItem::new("ctx-delete-perm", "Delete Permanent")
                        .with_shortcut("Shift+Del")
                        .with_icon(Some(Icon::DeleteForever))
                        .with_danger(true)
                        .with_enabled(file_ops_enabled),
                ),
            ]);
            let ctx_out = owned_popup_menu_with_options(
                &ctx,
                "canvas_context_menu",
                self.canvas_context_anchor,
                &ctx_entries,
                &mut self.canvas_context_menu_open,
                PopupMenuOptions {
                    trigger_rect: None,
                    trailing_check: true,
                    stay_open_ids: &[],
                },
            );
            if let Some(clicked) = ctx_out.clicked_id {
                if let Some(pitem) = plugin_ctx_items.iter().find(|i| i.unique_id == clicked) {
                    intents.push(trigger_to_intent(
                        &pitem.plugin_id,
                        &pitem.spec.id,
                        &pitem.spec.trigger,
                    ));
                } else {
                    match clicked.as_str() {
                        "ctx-open" => intents.push(ViewerUiIntent::OpenDialogRequested),
                        "ctx-edit" => intents.push(ViewerUiIntent::EditImageRequested),
                        "ctx-open-with" => intents.push(ViewerUiIntent::OpenWithDialogRequested),
                        "ctx-more-quick-edit" => intents.push(ViewerUiIntent::ToggleQuickEditPanel),
                        "ctx-more-color" => intents.push(ViewerUiIntent::ToggleColorPanel),
                        "ctx-more-export" => intents.push(ViewerUiIntent::OpenExportDialog),
                        "ctx-more-print" => intents.push(ViewerUiIntent::OpenPrintDialog),
                        "ctx-more-open-folder" => {
                            intents.push(ViewerUiIntent::OpenFolderDialogRequested)
                        }
                        "ctx-copy-image" => intents.push(ViewerUiIntent::CopyImageContentRequested),
                        "ctx-copy-path" => intents.push(ViewerUiIntent::CopyPathRequested),
                        "ctx-copy-to" => intents.push(ViewerUiIntent::CopyToRequested),
                        "ctx-move-to" => intents.push(ViewerUiIntent::MoveToRequested),
                        "ctx-trash" => intents.push(ViewerUiIntent::MoveToTrashRequested),
                        "ctx-delete-perm" => intents.push(ViewerUiIntent::DeletePermanentRequested),
                        _ => {}
                    }
                }
            }
        } else if ui_locked {
            self.canvas_context_menu_open = false;
            self.toolbar_overflow_open = false;
            self.reader_options_open = false;
            self.workspace_menu_open = false;
        } else {
            self.context_target_path = None;
            self.context_target_item_id = None;
        }

        if system_dialog_open {
            let msg = if self.open_folder_dialog.is_open()
                || self.copy_to_dialog.is_open()
                || self.move_to_dialog.is_open()
                || self.install_plugin_dialog.is_open()
                || self.python_bin_dialog.is_open()
            {
                "Waiting for system folder dialog..."
            } else if self.open_with_dialog.is_open() {
                "Waiting for system Open With dialog..."
            } else if self.custom_font_dialog.is_open() {
                "Waiting for system font dialog..."
            } else {
                "Waiting for system file dialog..."
            };
            let scrim_rect = render_modal_lock_scrim_with_rect(&ctx, msg);
            self.semantics.push(ViewportSemanticNode {
                id: "modal-lock-scrim".to_owned(),
                role: "dialog".to_owned(),
                label: msg.to_owned(),
                rect: Some(scrim_rect),
                enabled: true,
                selected: false,
                visible: true,
                value: Some("locked".to_owned()),
            });
        } else if self.confirm_open {
            let decision = if let Some(op) = &self.pending_confirm {
                let (title, message, confirm_lbl) = match op {
                    PendingConfirmOp::MoveToTrash(p) => (
                        "Move to Trash",
                        format!(
                            "Move '{}' to Trash?",
                            p.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                        ),
                        "Move to Trash",
                    ),
                    PendingConfirmOp::DeletePermanent(p) => (
                        "Delete Permanently",
                        format!(
                            "Permanently delete '{}'? This cannot be undone.",
                            p.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                        ),
                        "Delete Permanently",
                    ),
                    PendingConfirmOp::OverwriteCopy { src, dest_dir } => (
                        "Overwrite Existing File",
                        format!(
                            "'{}' already exists in '{}'. Overwrite it?",
                            src.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
                            dest_dir.display()
                        ),
                        "Overwrite",
                    ),
                    PendingConfirmOp::OverwriteMove { src, dest_dir } => (
                        "Overwrite Existing File",
                        format!(
                            "'{}' already exists in '{}'. Overwrite and move?",
                            src.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
                            dest_dir.display()
                        ),
                        "Overwrite",
                    ),
                };
                confirm_dialog(
                    &ctx,
                    title,
                    &message,
                    confirm_lbl,
                    "Cancel",
                    &mut self.confirm_open,
                )
            } else {
                self.confirm_open = false;
                None
            };
            if let Some(accepted) = decision {
                let op = self.pending_confirm.take();
                if accepted && let Some(op) = op {
                    match op {
                        PendingConfirmOp::MoveToTrash(p) => match move_to_trash(&p) {
                            Ok(()) => {
                                self.set_notice("Moved to Trash");
                                self.submit_command(ViewerCommand::RemoveCurrentItem);
                            }
                            Err(e) => self.set_notice(format!("Trash failed: {e}")),
                        },
                        PendingConfirmOp::DeletePermanent(p) => match delete_file_permanently(&p) {
                            Ok(()) => {
                                self.set_notice("Permanently deleted file");
                                self.submit_command(ViewerCommand::RemoveCurrentItem);
                            }
                            Err(e) => self.set_notice(format!("Delete failed: {e}")),
                        },
                        PendingConfirmOp::OverwriteCopy { src, dest_dir } => {
                            match copy_file_to_dir(&src, &dest_dir, true) {
                                Ok(dst) => self.set_notice(format!("Copied to {}", dst.display())),
                                Err(e) => self.set_notice(e),
                            }
                        }
                        PendingConfirmOp::OverwriteMove { src, dest_dir } => {
                            match move_file_to_dir(&src, &dest_dir, true) {
                                Ok(dst) => {
                                    self.set_notice(format!("Moved to {}", dst.display()));
                                    self.submit_command(ViewerCommand::RemoveCurrentItem);
                                }
                                Err(e) => self.set_notice(e),
                            }
                        }
                    }
                }
            } else if !self.confirm_open {
                self.pending_confirm = None;
            }
        } else if self.export_path_dialog.is_open() {
            let scrim_rect =
                render_modal_lock_scrim_with_rect(&ctx, "Waiting for the Save As dialog…");
            self.semantics.push(ViewportSemanticNode {
                id: "modal-lock-scrim".to_owned(),
                role: "dialog".to_owned(),
                label: "Waiting for the Save As dialog…".to_owned(),
                rect: Some(scrim_rect),
                enabled: true,
                selected: false,
                visible: true,
                value: Some("locked".to_owned()),
            });
        } else if self.export_dialog_open {
            if !self.print_destinations_requested {
                // Lazy: the first Print attempt is the only thing that touches CUPS.
                self.print_destinations_requested = true;
                self.submit_command(ViewerCommand::PrintDestinations { refresh: false });
            }
            let destinations = state.print_destinations.clone();
            if let Some(outcome) = render_export_dialog(
                &ctx,
                export_dialog::ExportDialogCtx {
                    open: &mut self.export_dialog_open,
                    draft: &mut self.export_draft,
                    state: &state,
                    staged: &self.quick_edit_draft,
                    color: (!self.color_params.is_identity()).then_some(&self.color_params),
                    destinations: destinations.as_deref(),
                    cups_available: self.cups_available,
                },
                &mut self.semantics,
            ) {
                if let Some(cmd) = outcome.command {
                    self.submit_command(cmd);
                    self.export_dialog_open = false;
                }
                if outcome.closed {
                    self.export_dialog_open = false;
                }
                if outcome.browse_requested && !self.export_path_dialog.is_open() {
                    let current_target = match self.export_draft.mode {
                        ExportMode::Export => self.export_draft.output.trim(),
                        ExportMode::Print => self.export_draft.print_pdf_path.trim(),
                    };
                    let starting_dir = current_target
                        .is_empty()
                        .then_some(())
                        .and_then(|()| state.current_path.as_deref())
                        .and_then(|p| Path::new(p).parent().map(Path::to_path_buf));
                    let default_name = Path::new(current_target)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_owned);
                    let (dialog_title, picker_format) = match self.export_draft.mode {
                        ExportMode::Export => ("Export Image As", self.export_draft.format),
                        ExportMode::Print => ("Save Print PDF As", ViewerExportFormat::Pdf),
                    };
                    self.export_path_dialog.save_file(
                        &ctx,
                        dialog_title,
                        starting_dir,
                        default_name,
                        export_dialog::file_filters(picker_format),
                    );
                }
            }
            if let Some(picked) = self.export_path_dialog.poll()
                && let Some(path) = picked
            {
                match self.export_draft.mode {
                    ExportMode::Export => {
                        self.export_draft.output = path.to_string_lossy().into_owned();
                        self.export_draft.output_edited = true;
                        self.export_draft.format = ViewerExportFormat::from_path(&path);
                    }
                    ExportMode::Print => {
                        self.export_draft.print_pdf_path = path.to_string_lossy().into_owned();
                        self.export_draft.print_pdf_edited = true;
                    }
                }
            }
        } else if self.prefs.show_settings_dialog {
            let outcome = render_settings_dialog(
                &ctx,
                &mut self.prefs,
                &mut self.config,
                &mut self.semantics,
            );
            if outcome.config_changed {
                self.prefs
                    .sync_into_config_and_save(&mut self.config, &self.config_file_path);
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::Vec2::new(
                    self.config.window.min_width_pt.max(380) as f32,
                    self.config.window.min_height_pt.max(300) as f32,
                )));
            }
            if outcome.io_mode_changed {
                self.io_gate.set_mode(self.config.io.mode);
                self.submit_command(ViewerCommand::SetIoMode {
                    mode: self.config.io.mode,
                });
            }
            if let Some(role) = outcome.browse_companion_role {
                self.pending_companion_role = Some(role);
                let title = match role {
                    ViewerCompanionRole::Editor => "Choose Image Editor Executable",
                    ViewerCompanionRole::Manager => "Choose File / Image Manager Executable",
                };
                let _ = self.companion_app_dialog.pick_executable(&ctx, title, None);
            }
            if outcome.browse_custom_font {
                let _ = self.custom_font_dialog.pick_file(
                    &ctx,
                    "Choose UI Font File",
                    None,
                    vec![FileFilterSpec::new("Font Files", &["ttf", "otf", "ttc"])],
                );
            }
            if outcome.browse_install_plugin {
                let _ = self.install_plugin_dialog.pick_folder(
                    &ctx,
                    "Select Plugin Folder (containing plugin.json)",
                    None,
                );
            }
            if outcome.browse_global_python {
                let _ =
                    self.python_bin_dialog
                        .pick_executable(&ctx, "Select Python Interpreter", None);
            }
            if outcome.plugins_changed && self.state_rx.borrow().plugin_catalog.is_some() {
                self.submit_command(ViewerCommand::PluginList { refresh: true });
            }
        }

        if !intents.is_empty() && !ui_locked {
            self.apply_intents(&ctx, frame, intents);
        }

        self.frame_id += 1;
        if state.load_status != LoadStatus::Loading {
            self.rendered_revision = state.revision;
        }
        self.last_nodes = self.semantics.nodes().to_vec();

        if self.frame_id == 1 {
            let ms = self.milestones.mark_gui_frame_ready();
            tracing::info!(
                target: "viewer::perf",
                elapsed_ms = ms,
                desktop = scale_state.desktop.as_str(),
                backend = scale_state.backend.as_str(),
                native_ppp = scale_state.native_pixels_per_point,
                effective_ppp = scale_state.effective_pixels_per_point,
                font = %self.active_font.resolved_family_label,
                filmstrip_visible = self.prefs.show_filmstrip,
                "gui_frame_ready"
            );
        }

        self.fulfill_ui_trees();
        self.process_pending_actions(&ctx);
        self.process_pending_screenshots(
            &ctx,
            state.load_status == LoadStatus::Loading,
            state.scan_in_progress,
        );
        let ui_elapsed_ms = ui_t0.elapsed().as_secs_f64() * 1000.0;
        if ui_elapsed_ms > 16.0 {
            tracing::debug!(
                target: "viewer::perf",
                frame_id = self.frame_id,
                ui_elapsed_ms,
                actively_resizing,
                "slow_ui_frame"
            );
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.prefs
            .viewport_bg
            .resolve_rgb(self.prefs.viewport_custom_rgb)
            .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b).to_normalized_gamma_f32())
            .unwrap_or_else(|| visuals.extreme_bg_color.to_normalized_gamma_f32())
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.prefs.window_width = self.last_normal_window_size_pt[0].clamp(380, 7680);
        self.prefs.window_height = self.last_normal_window_size_pt[1].clamp(300, 4320);
        self.prefs.window_maximized = self.last_window_maximized;
        // Sidebar panels are session-only and always reopen docked (never saved across restarts).
        self.prefs.show_info = false;
        self.prefs.show_inspector = false;
        self.prefs.show_color_panel = false;
        self.prefs.open_plugin_panels.clear();
        self.prefs.show_quick_edit_panel = false;
        self.prefs.sidebar_order.clear();
        self.prefs.sidebar_collapsed.clear();
        self.prefs.sidebar_floating = None;
        self.prefs.sidebar_floating_rects.clear();
        self.prefs.save_ui_state(
            &self.paths.ui_state_file(),
            self.config.window.remember_ui_state,
        );
        self.thumb_coord.shutdown();
        self.thumb_textures.clear();
        self.tiled_pool.clear();
        self.tex_cache.clear();
        for item in self.pending_screenshots.drain(..) {
            let _ = item.reply.send(Err(ProtocolError::new(
                ERR_TARGET_UNAVAILABLE,
                "GUI window closed before screenshot completed",
            )));
        }
        for reply in self.pending_ui_trees.drain(..) {
            let _ = reply.send(Err(ProtocolError::new(
                ERR_TARGET_UNAVAILABLE,
                "GUI window closed",
            )));
        }
        let _ = self.quit_tx.send(true);
    }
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
            eprintln!("failed to build tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    let resolved_instance = match resolve_gui_launch_decision(
        rt.handle(),
        GuiLaunchPolicyRequest {
            profile: cli.profile.as_deref(),
            sandbox_dir: cli.sandbox_dir.clone(),
            explicit_instance: cli.instance.as_deref(),
            explicit_config: cli.config.as_deref(),
            force_new_window: cli.new_window,
            force_reuse_window: cli.reuse_window,
            initial_files: &cli.files,
        },
    ) {
        Ok(GuiLaunchDecision::StartNewWindow(inst)) => inst,
        Ok(
            GuiLaunchDecision::ForwardedToRunningInstance
            | GuiLaunchDecision::AlreadyRunningSingleWindow,
        ) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "code": "invalid_identity", "message": err })
            );
            return ExitCode::FAILURE;
        }
    };

    let egui_ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let wake_slot = egui_ctx_slot.clone();
    let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Ok(guard) = wake_slot.lock()
            && let Some(ctx) = guard.as_ref()
        {
            ctx.request_repaint();
        }
    });

    let focus_seq = Arc::new(AtomicU64::new(0));
    let pending_activation_token: PendingActivationTokenSlot = Arc::new(Mutex::new(None));
    let focus_seq_hook = focus_seq.clone();
    let token_slot_hook = pending_activation_token.clone();
    let wake_on_focus = wake_fn.clone();
    let focus_hook: WindowFocusHook = Arc::new(move |token| {
        if let Some(tok) = token.filter(|t| !t.trim().is_empty())
            && let Ok(mut guard) = token_slot_hook.lock()
        {
            *guard = Some(tok);
        }
        focus_seq_hook.fetch_add(1, Ordering::Release);
        wake_on_focus();
    });

    let initial_open_hint = cli.files.first().cloned();
    let (debug_router, debug_rx) = DebugRouter::with_gui_channel(32, Some(wake_fn.clone()));
    let filmstrip_diag_slot: FilmstripDiagnosticsSlot =
        Arc::new(RwLock::new(FilmstripDiagnostics::default()));
    let viewport_diag_slot: ViewportDiagnosticsSlot =
        Arc::new(RwLock::new(ViewportDiagnostics::default()));
    let gpu_max_texture_side_slot: GpuMaxTextureSideSlot = Arc::new(AtomicU32::new(4096));

    let host = match StartedViewerHost::start_on(
        rt.handle(),
        HostLaunchConfig {
            profile: cli.profile,
            sandbox_dir: cli.sandbox_dir,
            instance: resolved_instance.clone(),
            mode: "gui".to_owned(),
            config_path: cli.config,
            max_dimension_override: cli.max_dimension,
            io_mode_override: cli.io_mode.map(Into::into),
            initial_files: cli.files,
            with_stderr_log: !cli.quiet_stderr,
            filmstrip_diag: Some(filmstrip_diag_slot.clone()),
            viewport_diag: Some(viewport_diag_slot.clone()),
            gpu_max_texture_side: Some(gpu_max_texture_side_slot.clone()),
            focus_hook: Some(focus_hook),
            repaint_hook: Some(wake_fn.clone()),
        },
        debug_router,
    ) {
        Ok(h) => h,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "code": "startup_failed", "message": err })
            );
            return ExitCode::FAILURE;
        }
    };

    let decode_before_show = initial_open_hint.is_some()
        && host.config.window.startup_open == StartupOpenMode::DecodeFirst;
    if decode_before_show {
        let mut state = host.core.subscribe_state();
        let mut quit = host.quit_rx.clone();
        rt.block_on(async {
            tokio::select! {
                _ = state.wait_for(|state| state.load_status != LoadStatus::Loading) => {}
                _ = quit.wait_for(|quit| *quit) => {}
            }
        });
        if *host.quit_rx.borrow() {
            rt.block_on(host.shutdown());
            return ExitCode::SUCCESS;
        }
    }

    let mut state_watch = host.core.subscribe_state();
    let mut frame_watch = host.frames.subscribe();
    let mut quit_watch = host.quit_rx.clone();
    let wake_on_change = wake_fn.clone();
    rt.spawn(async move {
        loop {
            tokio::select! {
                res = state_watch.changed() => {
                    if res.is_err() { break; }
                    wake_on_change();
                }
                res = frame_watch.changed() => {
                    if res.is_err() { break; }
                    wake_on_change();
                }
                res = quit_watch.changed() => {
                    wake_on_change();
                    if res.is_err() || *quit_watch.borrow() { break; }
                }
            }
        }
    });

    let app_core = host.core.clone();
    let app_io_gate = host.io_gate.clone();
    let app_journal = host.journal.clone();
    let app_state_rx = host.core.subscribe_state();
    let app_frame_rx = host.frames.subscribe();
    let app_reader_hub = host.reader_hub.clone();
    let app_quit_rx = host.quit_rx.clone();
    let app_quit_tx = host.quit_tx.clone();
    let app_milestones = host.milestones.clone();
    let app_paths = host.paths.clone();
    let app_config_path = host.config_file_path.clone();
    let app_config = host.config.clone();
    let app_limits = host.limits;
    let _first_frame_prepared =
        decode_before_show && app_state_rx.borrow().load_status == LoadStatus::Ready;

    let mut initial_prefs = ViewerUiPrefs::load(&app_paths.ui_state_file(), &app_config);
    let ram_budget_bytes = usize::from(app_config.cache.thumbnail_ram_mib) * 1024 * 1024;
    let gpu_budget_bytes = usize::from(app_config.cache.thumbnail_gpu_mib) * 1024 * 1024;
    let gpu_tile_budget_bytes = usize::from(app_config.cache.gpu_tile_budget_mib) * 1024 * 1024;

    let mut thumb_coord = ThumbnailCoordinator::new(
        rt.handle().clone(),
        app_io_gate.clone(),
        app_limits,
        app_config.decode.auto_orient_exif,
        ram_budget_bytes,
        wake_fn,
    );
    if initial_prefs.show_filmstrip {
        thumb_coord.set_visible(true);
    }

    let dpi_ctl = DpiController::detect_host();
    let rt_handle = rt.handle().clone();

    initial_prefs.show_info = false;
    initial_prefs.show_inspector = false;
    initial_prefs.show_color_panel = false;
    initial_prefs.open_plugin_panels.clear();
    initial_prefs.show_quick_edit_panel = false;
    let init_show_color_panel = false;
    let mut init_sidebar_dock = SidebarDockState::new(VIEWER_SIDEBAR_PANELS);

    let [min_w, min_h] = viewer_min_window_pt(&app_config);
    let (init_w, init_h) = match app_config.window.startup_fit {
        StartupWindowFitMode::AutoFit => {
            let pre_dims = if let Some(frame0) = app_frame_rx.borrow().as_ref() {
                Some([frame0.image.width, frame0.image.height])
            } else if !decode_before_show
                && let Some(hint) = initial_open_hint.as_deref()
                && let Some(candidate) = decode_uri_or_path(hint)
                && candidate.is_file()
            {
                probe_oriented_dimensions(
                    &candidate,
                    &app_limits,
                    app_config.decode.auto_orient_exif,
                )
                .ok()
            } else {
                None
            };

            if let Some(image_size_px) = pre_dims {
                let est_mon = match (
                    initial_prefs.last_monitor_w_pt,
                    initial_prefs.last_monitor_h_pt,
                ) {
                    (Some(mw), Some(mh)) if mw >= 640 && mh >= 480 => [mw as f32, mh as f32],
                    _ => [1280.0, 820.0],
                };
                let host_native_ppp = initial_prefs
                    .last_native_ppp_milli
                    .map(|m| (m as f32 / 1000.0).clamp(1.0, 4.0))
                    .or_else(|| dpi_ctl.probe().xft_dpi.map(|d| (d / 96.0).clamp(1.0, 4.0)))
                    .unwrap_or(1.0);
                let est_ppp = (host_native_ppp * f32::from(initial_prefs.ui_scale_pct) / 100.0)
                    .clamp(0.75, 4.0);
                let chrome_size_pt = viewer_startup_chrome_size_with_toolbar_pt(
                    initial_prefs.show_info,
                    initial_prefs.show_inspector,
                    init_show_color_panel,
                    false,
                    &[],
                    &mut init_sidebar_dock,
                    initial_prefs.show_filmstrip,
                    app_config.filmstrip.overlay,
                    initial_prefs.tile_height_pt,
                    if initial_prefs.toolbar.placement == ToolbarPlacement::Hud {
                        0.0
                    } else {
                        ToolbarMetrics::from_icon_size(initial_prefs.toolbar_icon_size).bar_height
                    },
                );
                let fit = compute_startup_window_fit(StartupWindowFitInput {
                    image_size_px,
                    monitor_size_pt: est_mon,
                    pixels_per_point: est_ppp,
                    chrome_size_pt,
                    max_screen_fraction: f32::from(app_config.window.max_screen_pct) / 100.0,
                    min_window_pt: [min_w, min_h],
                });
                (fit.target_window_pt[0], fit.target_window_pt[1])
            } else {
                (min_w, min_h)
            }
        }
        StartupWindowFitMode::RememberLastSize => (
            initial_prefs.window_width as f32,
            initial_prefs.window_height as f32,
        ),
        StartupWindowFitMode::FixedSize => (
            app_config.window.fixed_width_pt as f32,
            app_config.window.fixed_height_pt as f32,
        ),
    };
    let init_maximized = app_config.window.startup_fit == StartupWindowFitMode::RememberLastSize
        && initial_prefs.window_maximized;
    let init_startup_fit_done = app_config.window.startup_fit != StartupWindowFitMode::AutoFit;
    let init_normal_size_pt = [initial_prefs.window_width, initial_prefs.window_height];
    let base_title = format!("{} [{}]", host.identity.display_name, resolved_instance);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(base_title.clone())
            .with_app_id(host.identity.app_id.clone())
            .with_min_inner_size([min_w, min_h])
            .with_inner_size([init_w.max(min_w), init_h.max(min_h)])
            .with_maximized(init_maximized),
        multisampling: if app_config.appearance.anti_aliasing
            == viewer_protocol::ConfigAntiAliasingMode::HighQuality
        {
            4
        } else {
            0
        },
        renderer: eframe::Renderer::Glow,
        glow_options: eframe::egui_glow::GlowConfiguration {
            hardware_acceleration: if app_config.appearance.hardware_acceleration {
                eframe::egui_glow::HardwareAcceleration::Preferred
            } else {
                eframe::egui_glow::HardwareAcceleration::Off
            },
            ..Default::default()
        },
        ..Default::default()
    };

    let gui_res = eframe::run_native(
        "Photon Viewer",
        options,
        Box::new(move |cc| {
            if let Ok(mut g) = egui_ctx_slot.lock() {
                *g = Some(cc.egui_ctx.clone());
            }
            let mut font_mgr = FontManager::new(false);
            let active_font = font_mgr.sync_policy(
                &cc.egui_ctx,
                dpi_ctl.probe().desktop,
                &initial_prefs.font_policy(),
            );
            let mut theme_ctl = ThemeController::new();
            theme_ctl.sync(
                &cc.egui_ctx,
                initial_prefs.theme_mode,
                1.0,
                &active_font.egui_family,
            );

            let init_show_color_panel = initial_prefs.show_color_panel;

            Ok(Box::new(ViewerEguiApp {
                rt_handle,
                core: app_core,
                io_gate: app_io_gate,
                journal: app_journal,
                state_rx: app_state_rx,
                frame_rx: app_frame_rx,
                reader_hub: app_reader_hub,
                quit_rx: app_quit_rx,
                quit_tx: app_quit_tx,
                debug_rx,
                milestones: app_milestones,
                paths: app_paths,
                config_file_path: app_config_path,
                config: app_config,
                prefs: initial_prefs,
                dpi_ctl,
                font_mgr,
                active_font,
                theme_ctl,
                open_dialog: PendingDialog::new(),
                open_folder_dialog: PendingDialog::new(),
                open_with_dialog: PendingDialog::new(),
                copy_to_dialog: PendingDialog::new(),
                move_to_dialog: PendingDialog::new(),
                companion_app_dialog: PendingDialog::new(),
                custom_font_dialog: PendingDialog::new(),
                install_plugin_dialog: PendingDialog::new(),
                python_bin_dialog: PendingDialog::new(),
                pending_companion_role: None,
                pending_copy_src: None,
                pending_move_src: None,
                pending_confirm: None,
                confirm_open: false,
                clipboard: ClipboardService::new(),
                toolbar_overflow_open: false,
                reader_options_open: false,
                reader_options_anchor: egui::Pos2::ZERO,
                reader_options_btn_rect: None,
                workspace_menu_open: false,
                workspace_menu_anchor: egui::Pos2::ZERO,
                workspace_btn_rect: None,
                canvas_context_menu_open: false,
                canvas_context_anchor: egui::Pos2::ZERO,
                context_target_path: None,
                context_target_item_id: None,
                manhwa_scroll_to_idx: None,
                status_notice: None,
                show_color_panel: init_show_color_panel,
                color_options_open: false,
                color_options_anchor: egui::Pos2::ZERO,
                color_options_btn_rect: None,
                color_params: ColorAdjustParams::default(),
                color_revision: 0,
                last_color_content_gen: 0,
                sidebar_dock: init_sidebar_dock,
                tex_cache: GenerationTextureCache::new(),
                reader_tex_cache: ReaderTextureCache::default(),
                tiled_pool: TiledViewportPool::new(gpu_tile_budget_bytes),
                thumb_coord,
                thumb_textures: ThumbnailTexturePool::new(gpu_budget_bytes)
                    .with_max_uploads_per_frame(3),
                filmstrip_view: FilmstripViewState::default(),
                filmstrip_diag_slot,
                viewport_diag_slot,
                gpu_max_texture_side_slot,
                semantics: SemanticCollector::new(),
                last_nodes: Vec::new(),
                injected_events: Vec::new(),
                pending_screenshots: VecDeque::new(),
                pending_ui_trees: Vec::new(),
                pending_actions: Vec::new(),
                window_ctl: WindowCommandController::new(),
                pending_window_cmd: None,
                frame_id: 0,
                rendered_revision: 0,
                rendered_generation: 0,
                last_pending_more_tiles: false,
                last_window_size: [init_w as u32, init_h as u32],
                last_normal_window_size_pt: init_normal_size_pt,
                last_window_maximized: init_maximized,
                last_content_size_pt: None,
                last_resize_at: None,
                last_ppp: 1.0,
                last_effective_pixel_scale: 1.0,
                last_top_bar_visible: true,
                last_bottom_bar_visible: true,
                hud_reveal_until: None,
                manhwa_headroom: ManhwaChromeHeadroom::default(),
                is_fullscreen: false,
                focus_seq,
                handled_focus_seq: 0,
                pending_activation_token,
                focus_helper: WindowFocusHelper::new(),
                last_monitor_saved: false,
                startup_fit_attempts: 0,
                // Always verify AutoFit once mapped so Wayland's real monitor_size & PPP apply.
                startup_fit_done: init_startup_fit_done,
                close_sent: false,
                open_plugin_panels: Vec::new(),
                plugin_panel_options_open: None,
                pending_plugin_shortcut: None,
                last_plugin_region: None,
                last_overlay_toolbar_rect: None,
                show_quick_edit_panel: false,
                quick_edit_draft: QuickEditDraft::default(),
                crop_drag_session: None,
                export_draft: ExportDialogDraft::default(),
                export_dialog_open: false,
                export_path_dialog: PendingDialog::new(),
                print_destinations_requested: false,
                cups_available: cups_available(),
                quick_edit_preview: components::quick_edit_preview::QuickEditPreviewCache::new(),
                base_title,
                last_title_size: None,
            }))
        }),
    );

    rt.block_on(host.shutdown());

    match gui_res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "code": "gui_error", "message": err.to_string() })
            );
            ExitCode::FAILURE
        }
    }
}

fn to_kit_launch_mode(mode: fw_protocol::CompanionAppMode) -> CompanionLaunchMode {
    match mode {
        fw_protocol::CompanionAppMode::PhotonBuiltIn => CompanionLaunchMode::BuiltInSibling,
        fw_protocol::CompanionAppMode::SystemDefault => CompanionLaunchMode::SystemDefault,
        fw_protocol::CompanionAppMode::Custom => CompanionLaunchMode::Custom,
    }
}

fn launch_viewer_companion_editor(
    spec: &fw_protocol::CompanionAppSpec,
    target: Option<&Path>,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let profile_is_dev = std::env::var("PHOTON_VIEWER_PROFILE")
        .map(|p| p.eq_ignore_ascii_case("dev"))
        .unwrap_or(false);
    let candidates: [&str; 2] = if profile_is_dev {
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
            sibling_profile_env: profile_is_dev.then_some(("PHOTON_EDITOR_PROFILE", "dev")),
            sibling_file_prefix_arg: None,
            system_reveal_parent: false,
        },
        target,
        activation_token,
    )
}

fn launch_viewer_companion_manager(
    spec: &fw_protocol::CompanionAppSpec,
    target: Option<&Path>,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let profile_is_dev = std::env::var("PHOTON_VIEWER_PROFILE")
        .map(|p| p.eq_ignore_ascii_case("dev"))
        .unwrap_or(false);
    let candidates: [&str; 2] = if profile_is_dev {
        ["photon-image-manager-dev", "photon-image-manager"]
    } else {
        ["photon-image-manager", "photon-image-manager-dev"]
    };
    launch_companion_app_with_activation(
        &CompanionAppLaunchSpec {
            role_label: "File / Image Manager",
            mode: to_kit_launch_mode(spec.mode),
            custom_command: spec.custom_command.as_deref(),
            sibling_candidates: &candidates,
            sibling_profile_env: profile_is_dev.then_some(("PHOTON_MANAGER_PROFILE", "dev")),
            sibling_file_prefix_arg: Some("--reveal"),
            system_reveal_parent: true,
        },
        target,
        activation_token,
    )
}

const VIEWER_SIDEBAR_PANELS: &[&str] = &["info", "inspector", "color_adjust", "quick_edit"];
const VIEWER_DEFAULT_SIDEBAR_WIDTH_PT: f32 = 268.0;

/// Working image size for Quick Edit (`preview_size` after `edit.stack`, or original `image_info`
/// when no edits are stacked yet).
fn edit_source_size(state: &ViewerState) -> Option<[u32; 2]> {
    match state.load_status {
        LoadStatus::Ready => {
            if !state.edit.stack.is_empty()
                && let Some(sz) = state.edit.preview_size
            {
                return Some(sz);
            }
            state.image_info.as_ref().map(|i| {
                if state.rotation_deg.rem_euclid(180) == 90 {
                    [i.height, i.width]
                } else {
                    [i.width, i.height]
                }
            })
        }
        _ => None,
    }
}

/// Quick Edit works on one decoded bitmap: single view, on a real file we can read at full res.
fn quick_edit_supported(state: &ViewerState) -> bool {
    state.view_mode == ViewerViewMode::Single
        && state
            .current_path
            .as_deref()
            .is_some_and(|p| !VirtualEntryRef::is_virtual(std::path::Path::new(p)))
}

fn quick_edit_can_save_in_place(state: &ViewerState) -> bool {
    quick_edit_supported(state)
        && state.current_path.as_deref().is_some_and(|p| {
            viewer_protocol::ViewerExportFormat::try_from_raster_path(std::path::Path::new(p))
                .is_some()
        })
}

/// `true` when the CUPS client binaries the Print path shells out to are on `PATH`.
fn cups_available() -> bool {
    let probe = |bin: &str| {
        std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(bin);
                candidate.is_file()
            })
        })
    };
    probe("lp") && probe("lpstat")
}

fn viewer_min_window_pt(cfg: &ViewerConfig) -> [f32; 2] {
    [
        cfg.window.min_width_pt.max(380) as f32,
        cfg.window.min_height_pt.max(300) as f32,
    ]
}

#[allow(clippy::too_many_arguments)]
fn viewer_startup_chrome_size_with_toolbar_pt(
    show_info: bool,
    show_inspector: bool,
    show_color_panel: bool,
    show_quick_edit_panel: bool,
    extra_panel_ids: &[&str],
    sidebar_dock: &mut SidebarDockState,
    show_filmstrip: bool,
    filmstrip_overlay: bool,
    tile_height_pt: u16,
    toolbar_bar_height_pt: f32,
) -> [f32; 2] {
    let mut active_panel_ids: Vec<&str> = VIEWER_SIDEBAR_PANELS
        .iter()
        .copied()
        .zip([
            show_info,
            show_inspector,
            show_color_panel,
            show_quick_edit_panel,
        ])
        .filter_map(|(id, visible)| visible.then_some(id))
        .collect();
    active_panel_ids.extend_from_slice(extra_panel_ids);
    let sidebar_w = if sidebar_dock
        .docked_visible_ids(&active_panel_ids)
        .is_empty()
    {
        0.0
    } else {
        VIEWER_DEFAULT_SIDEBAR_WIDTH_PT
    };
    let filmstrip_h = if show_filmstrip && !filmstrip_overlay {
        f32::from(tile_height_pt.clamp(64, 180))
    } else {
        0.0
    };
    [
        sidebar_w,
        toolbar_bar_height_pt.max(DesignTokens::TOOLBAR_HEIGHT)
            + DesignTokens::STATUSBAR_HEIGHT
            + filmstrip_h
            + 4.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_chrome_tracks_docked_sidebar_and_filmstrip_mode_accurately() {
        let mut dock = SidebarDockState::new_with_floating(
            &["inspector", "color_adjust"],
            &["inspector", "color_adjust"],
        );
        // Floating panels and overlay filmstrip reserve zero outer width/height chrome.
        assert_eq!(
            viewer_startup_chrome_size_with_toolbar_pt(
                false,
                true,
                false,
                false,
                &[],
                &mut dock,
                true,
                true,
                96,
                DesignTokens::TOOLBAR_HEIGHT,
            ),
            [
                0.0,
                DesignTokens::TOOLBAR_HEIGHT + DesignTokens::STATUSBAR_HEIGHT + 4.0
            ]
        );
        // Docked panel + docked filmstrip reserve exact sidebar width (276pt) and filmstrip height (96pt).
        dock.set_floating("inspector", false);
        assert_eq!(
            viewer_startup_chrome_size_with_toolbar_pt(
                false,
                true,
                false,
                false,
                &[],
                &mut dock,
                true,
                false,
                96,
                DesignTokens::TOOLBAR_HEIGHT,
            ),
            [
                VIEWER_DEFAULT_SIDEBAR_WIDTH_PT,
                DesignTokens::TOOLBAR_HEIGHT + DesignTokens::STATUSBAR_HEIGHT + 96.0 + 4.0
            ]
        );
    }

    #[test]
    fn startup_chrome_grows_with_larger_toolbar_buttons() {
        let mut dock = SidebarDockState::new(&["inspector"]);
        let base = viewer_startup_chrome_size_with_toolbar_pt(
            false,
            false,
            false,
            false,
            &[],
            &mut dock,
            false,
            false,
            96,
            DesignTokens::TOOLBAR_HEIGHT,
        );
        let large = ToolbarMetrics::from_icon_size(viewer_protocol::ToolbarIconSize::new(256));
        assert!(large.bar_height > DesignTokens::TOOLBAR_HEIGHT);
        let grown = viewer_startup_chrome_size_with_toolbar_pt(
            false,
            false,
            false,
            false,
            &[],
            &mut dock,
            false,
            false,
            96,
            large.bar_height,
        );
        assert_eq!(grown[0], base[0]);
        assert!(grown[1] > base[1]);
    }

    #[test]
    fn startup_fit_respects_configured_min_window_for_portrait_and_small_images() {
        let mut cfg = ViewerConfig::default();
        cfg.window.min_width_pt = 380;
        cfg.window.min_height_pt = 300;
        let mut dock = SidebarDockState::new_with_floating(
            &["inspector", "color_adjust"],
            &["inspector", "color_adjust"],
        );
        let chrome = viewer_startup_chrome_size_with_toolbar_pt(
            false,
            false,
            false,
            false,
            &[],
            &mut dock,
            false,
            false,
            96,
            DesignTokens::TOOLBAR_HEIGHT,
        );

        let portrait = compute_startup_window_fit(StartupWindowFitInput {
            image_size_px: [800, 1600],
            monitor_size_pt: [1920.0, 1080.0],
            pixels_per_point: 1.0,
            chrome_size_pt: chrome,
            max_screen_fraction: 0.85,
            min_window_pt: viewer_min_window_pt(&cfg),
        });
        assert_eq!(portrait.target_window_pt, [427.0, 918.0]);

        let small = compute_startup_window_fit(StartupWindowFitInput {
            image_size_px: [480, 320],
            monitor_size_pt: [1920.0, 1080.0],
            pixels_per_point: 1.0,
            chrome_size_pt: chrome,
            max_screen_fraction: 0.85,
            min_window_pt: viewer_min_window_pt(&cfg),
        });
        assert_eq!(small.target_window_pt, [480.0, 384.0]);
    }

    #[test]
    fn manhwa_headroom_hides_on_scroll_down_and_reveals_on_scroll_up_with_edge_guards() {
        let mut h = ManhwaChromeHeadroom::default();
        let m = |scroll_y: f32| ManhwaScrollMetrics {
            scroll_y,
            max_scroll_y: 1000.0,
            programmatic_jump: false,
        };

        // At top of strip: always revealed.
        assert!(h.update(1, m(0.0)));
        assert!(h.update(1, m(10.0)));

        // Scroll past TOP_PIN_PT with delta < HIDE_DOWN_PT (10pt) stays revealed,
        // then accumulating >= HIDE_DOWN_PT hides.
        assert!(h.update(1, m(20.0)));
        assert!(!h.update(1, m(35.0)));

        // Small upward jitter below SHOW_UP_PT keeps it hidden.
        assert!(!h.update(1, m(30.0)));
        // Larger upward scroll >= SHOW_UP_PT -> reveals again.
        assert!(h.update(1, m(15.0)));

        // Scroll down again to hide, then test bottom-bounce guard near max_scroll_y.
        assert!(!h.update(1, m(980.0)));
        assert!(!h.update(1, m(1005.0)));
        assert!(!h.update(1, m(999.0)));

        // Returning to top or switching collection epoch resets to revealed.
        assert!(h.update(1, m(5.0)));
        assert!(!h.update(1, m(35.0)));
        assert!(h.update(2, m(90.0)));
    }
}
