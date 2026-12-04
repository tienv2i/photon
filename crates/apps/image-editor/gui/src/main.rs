//! Standalone GUI host (`photon-image-editor`) built directly on `eframe` 0.37 (`Glow`),
//! `comp-egui-kit`, `comp-egui-viewport`, and `editor-core` / `editor-host`.

mod clipboard_import;
mod components;
mod compositor_worker;
mod ui_prefs;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use clap::Parser;
use comp_egui_kit::size_binding::{SizeBindingNode, SizeField};
use comp_egui_kit::{
    ActiveFontInfo, ButtonVariant, ClipboardService, ColorPresetOption, CompanionAppLaunchSpec,
    CompanionLaunchMode, DesignTokens, DialogAction, DialogFooterButton, DialogFooterSpec,
    DpiController, FileFilterSpec, FontManager, Icon, ModalDialogOptions, OwnedPopupMenuEntry,
    PendingActivationTokenSlot, PendingDialog, PluginContextMenuEntryView,
    PluginContextMenuPlacement, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, RATIO_PRESETS,
    ScaleState, ScrubberSpec, SegmentOption, ThemeController, WindowFocusHelper, active_palette,
    apply_anti_aliasing, build_plugin_context_menu_sections, color_picker_dialog,
    fit_ratio_to_grid, format_ratio, labeled_scrubber, launch_companion_app_with_activation,
    lora_presets_for, modal_dialog_with_footer, modal_dialog_with_footer_opts,
    owned_popup_menu_with_options, paint_drop_overlay, poll_file_drop, preset_color_dropdown,
    render_modal_lock_scrim_with_rect, segmented_control_sized, set_use_svg_icons,
    setting_dimensions_row, setting_row, setting_toggle_row, width_height_ratio,
};
use comp_egui_viewport::{
    SemanticCollector, ViewportSemanticNode, WindowCommandController, WindowCommandOutcome,
    WindowCommandSpec, WindowControlKind, WindowResizeSpec, WindowResizeUnit,
    compute_scroll_zoom_factor, request_viewport_screenshot,
};
use comp_image::encode_png_rgba8;
use comp_open::{
    editor_dialog_filter_groups, editor_export_extensions, editor_open_extensions,
    editor_save_extensions,
};
use editor_core::{
    DiagnosticsSlot, EditorCoreCustom, SharedClipboardSlot, SharedDocumentStore, WindowFocusHook,
    copy_active_layer_to_clipboard, copy_merged_document_to_clipboard, new_shared_clipboard_slot,
    new_shared_document_store, set_shared_clipboard_rgba8,
};
use editor_host::{
    HostLaunchConfig, StartedEditorHost, load_editor_config, resolve_editor_config_path,
    resolve_editor_identity, save_editor_config, try_forward_open_to_default_instance,
};
use editor_protocol::{
    AdjustmentSpec, AutoAdjustmentKind, BlendMode, BrushKind, BrushStrokeParams, DocumentId,
    EditorCommand, EditorConfig, EditorDiagnostics, EditorResample, EditorState, EditorTool,
    FilterSpec, GridStyle, GuideOrientation, LayerEditTarget, LayerId, LayerKind, LayerMaskMode,
    SelectionMode, TransformSpec, TransformTargetKind,
};
use eframe::egui;
use egui::{Key, PointerButton, Pos2, Rect, TextEdit, Vec2};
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
use tokio::sync::{oneshot, watch};

use components::canvas_stage::{
    BrushCanvasState, CanvasPipelineState, GuideDragState, MoveLayerDragState, SelectionDragState,
    render_canvas_stage,
};
use components::doc_tabs::{DocTabsMenuState, render_doc_tabs};
use components::filter_dialogs::{
    AdjustmentModalState, FilterModalState, FilterPreviewCache, apply_tone_eyedropper,
    compute_active_layer_histogram, render_adjustment_modal, render_filter_modal,
};
use components::right_panels::{
    DockTabMenuState, LayerThumbTextureMap, LayersPanelUiState, anchor_3x3_grid,
    render_right_panels,
};
use components::settings_dialog::{
    EditorCompanionRole, apply_picked_companion_command_to_draft,
    apply_picked_custom_font_to_draft, apply_picked_plugin_install, render_editor_settings_dialog,
};
use components::status_bar::render_status_bar;
use components::tool_rail::render_tool_rail;
use components::top_bar::{PluginMenuPanelRef, render_top_bar};
use components::vector_transform_overlay::{
    VectorCanvasState, build_pen_vector_item, clear_path_node_selection, clear_vector_selection,
    collect_path_anchor_refs, resolve_shape_output, set_selected_layer_objects,
    set_selected_objects, set_selected_path_nodes, set_selected_vector_items,
};
use components::{
    AlignToolOptions, CanvasResizePreview, CanvasSizeModalState, ColorPickerTarget, CropToolState,
    EditorMenuKind, EditorUiIntent, FillToolOptions, GradientDraftState, GradientToolOptions,
    ImageSizeModalState, LayerContextTarget, LiquifyDragState, LiquifyToolOptions, MaskViewMode,
    ObjectCommitSelection, ObjectSelectOptions, PaintToolOptions, PasteOptionsState, PenDraftState,
    ResizeBackgroundChoice, SelectionToolOptions, ShapeToolOptions, TextToolOptions, TransformMode,
    TransformSession,
};
use ui_prefs::{EditorUiPrefs, load_editor_ui_state, save_editor_ui_state};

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

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-editor",
    version,
    about = "Standalone Photon Editor GUI built on Photon Framework"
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

    #[arg(long)]
    new_window: bool,

    #[arg(long)]
    no_default_doc: bool,

    #[arg(long)]
    quiet_stderr: bool,

    /// Optional initial file to open.
    target: Option<String>,
}

struct PendingScreenshot {
    request: ScreenshotRequest,
    enqueued_at: Instant,
    deadline: Instant,
    reply: oneshot::Sender<Result<ScreenshotArtifact, ProtocolError>>,
}

struct PendingFlattenModal {
    path: String,
    message: String,
    is_export: bool,
    quality: Option<u8>,
}

struct PendingPasteMeta {
    doc_id: DocumentId,
    prev_doc_revision: u64,
    prev_active_layer_id: Option<LayerId>,
    layer_name: String,
    width: u32,
    height: u32,
    cursor_offset: Option<[i32; 2]>,
    source_label: Option<String>,
}

enum PendingUrlFetchTarget {
    PasteIntoActiveDoc {
        at_doc_pos: Option<[i32; 2]>,
    },
    NewDocFromImage {
        title: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        background: Option<[u8; 3]>,
    },
    ProbeNewDocModal,
}

#[derive(Debug, Clone)]
enum PendingCloseAction {
    CloseDocs(Vec<DocumentId>),
    QuitApp,
}

#[derive(Debug, Clone)]
struct PendingUnsavedModal {
    doc_id: DocumentId,
    doc_title: String,
    remaining_dirty: usize,
    action: PendingCloseAction,
}

#[derive(Debug, Clone)]
struct GridOptionsDraft {
    show_grid: bool,
    spacing_px: u32,
    subdivisions: u8,
    style: GridStyle,
    color: [u8; 3],
    opacity_pct: u8,
    snap_tolerance_pt: u8,
}

impl Default for GridOptionsDraft {
    fn default() -> Self {
        Self {
            show_grid: true,
            spacing_px: 32,
            subdivisions: 4,
            style: GridStyle::Lines,
            color: [120, 160, 220],
            opacity_pct: 35,
            snap_tolerance_pt: 8,
        }
    }
}

struct EditorEguiApp {
    rt_handle: tokio::runtime::Handle,
    core: CoreHandle<editor_core::EditorCore>,
    doc_store: SharedDocumentStore,
    clipboard_slot: SharedClipboardSlot,
    clipboard: ClipboardService,
    state_rx: watch::Receiver<Arc<EditorState>>,
    quit_rx: watch::Receiver<bool>,
    quit_tx: watch::Sender<bool>,
    debug_rx: GuiDebugReceiver,
    milestones: MilestoneTracker,
    paths: AppPaths,
    config_file_path: PathBuf,
    ui_state_file_path: PathBuf,
    config: EditorConfig,
    prefs: EditorUiPrefs,
    dpi_ctl: DpiController,
    font_mgr: FontManager,
    active_font: ActiveFontInfo,
    theme_ctl: ThemeController,
    zoom: f32,
    pan: Vec2,
    fit_requested: bool,
    cursor_doc_px: Option<(i32, i32)>,
    canvas_pipeline: CanvasPipelineState,
    layer_thumbs: LayerThumbTextureMap,
    mask_thumbs: LayerThumbTextureMap,
    layer_drag_reorder: Option<LayerId>,
    layer_item_drag_reorder: Option<(LayerId, editor_protocol::VectorItemId)>,
    expanded_vector_layers: HashSet<LayerId>,
    rename_vector_item: Option<(LayerId, editor_protocol::VectorItemId, String)>,
    pending_object_selection: Option<ObjectCommitSelection>,
    drag_mask_layer: Option<LayerId>,
    mask_view: Option<(DocumentId, LayerId, MaskViewMode)>,
    layer_ctx_open: bool,
    layer_ctx_anchor: Pos2,
    layer_ctx_target: Option<LayerContextTarget>,
    opacity_gesture_id: Option<String>,
    move_drag: Option<MoveLayerDragState>,
    guide_drag: Option<GuideDragState>,
    selection_drag: Option<SelectionDragState>,
    selection_opts: SelectionToolOptions,
    paint_opts: PaintToolOptions,
    brush_canvas: BrushCanvasState,
    fill_opts: FillToolOptions,
    gradient_opts: GradientToolOptions,
    gradient_draft: Option<GradientDraftState>,
    liquify_opts: LiquifyToolOptions,
    liquify_drag: Option<LiquifyDragState>,
    crop_tool: CropToolState,
    shape_opts: ShapeToolOptions,
    pen_draft: PenDraftState,
    text_opts: TextToolOptions,
    align_opts: AlignToolOptions,
    object_opts: ObjectSelectOptions,
    adjustment_modal: Option<AdjustmentModalState>,
    filter_modal: Option<FilterModalState>,
    last_filter_spec: Option<FilterSpec>,
    filter_preview_cache: FilterPreviewCache,
    transform_session: Option<TransformSession>,
    last_transform_mode: TransformMode,
    last_transform: Option<(TransformSpec, EditorResample)>,
    vector_canvas: VectorCanvasState,
    opacity_digit_buf: Option<(u8, f64)>,
    next_gesture_seq: u64,
    open_file_dialog: PendingDialog<Vec<PathBuf>>,
    import_layer_dialog: PendingDialog<Vec<PathBuf>>,
    save_file_dialog: PendingDialog<Option<PathBuf>>,
    export_file_dialog: PendingDialog<Option<PathBuf>>,
    companion_app_dialog: PendingDialog<Option<PathBuf>>,
    custom_font_dialog: PendingDialog<Option<PathBuf>>,
    install_plugin_dialog: PendingDialog<Option<PathBuf>>,
    pending_companion_role: Option<EditorCompanionRole>,
    paste_options: Option<PasteOptionsState>,
    pending_paste_meta: Option<PendingPasteMeta>,
    pending_paste_after_new_doc: Option<(String, u32, u32, Option<String>)>,
    pending_new_doc_bg: Option<[u8; 3]>,
    pending_url_fetch: Option<(
        PendingUrlFetchTarget,
        mpsc::Receiver<Result<clipboard_import::DecodedExternalImage, String>>,
    )>,
    canvas_ctx_open: bool,
    canvas_ctx_anchor: Pos2,
    canvas_ctx_doc_px: Option<[i32; 2]>,
    pending_io_path: Option<(String, bool, Option<u8>)>,
    flatten_confirm_modal: Option<PendingFlattenModal>,
    unsaved_confirm_modal: Option<PendingUnsavedModal>,
    pending_close_after_save: Option<(DocumentId, PendingCloseAction)>,
    doc_tabs_menu: DocTabsMenuState,
    active_menu: Option<EditorMenuKind>,
    menu_anchors: Vec<(EditorMenuKind, Pos2, Rect)>,
    overflow_open: bool,
    overflow_anchor: Option<(Pos2, Rect)>,
    appearance_anchor: Option<(Pos2, Rect)>,
    open_flyout_group: Option<&'static str>,
    last_tool_per_group: std::collections::HashMap<&'static str, EditorTool>,
    flyout_anchor: Option<(Pos2, Rect)>,
    dock_tab_menu: Option<DockTabMenuState>,
    dock_add_menu: Option<(String, Pos2)>,
    new_doc_modal_open: bool,
    new_doc_title: String,
    new_doc_width: u32,
    new_doc_height: u32,
    new_doc_bg: Option<[u8; 3]>,
    new_doc_paste_clipboard: bool,
    new_doc_source_input: String,
    new_doc_clipboard_dims: Option<(u32, u32)>,
    new_doc_clipboard_label: Option<String>,
    new_layer_modal_open: bool,
    new_layer_name: String,
    new_layer_blend: BlendMode,
    new_layer_opacity_pct: f32,
    new_layer_clipped: bool,
    rename_layer_modal_open: bool,
    rename_layer_id: Option<LayerId>,
    rename_layer_input: String,
    rename_layer_just_opened: bool,
    rename_doc_modal_open: bool,
    rename_doc_id: Option<DocumentId>,
    rename_doc_is_file: bool,
    rename_doc_input: String,
    rename_doc_just_opened: bool,
    grid_options_modal_open: bool,
    grid_options_draft: GridOptionsDraft,
    new_guide_modal_open: bool,
    new_guide_orientation: GuideOrientation,
    new_guide_unit_percent: bool,
    new_guide_position_input: String,
    feather_modal_open: bool,
    fill_sel_modal_open: bool,
    fill_sel_source: u8, // 0=FG, 1=BG, 2=Black, 3=50% Gray, 4=White, 5=Custom
    fill_sel_custom_rgb: [u8; 3],
    fill_sel_opacity_pct: f32,
    stroke_sel_modal_open: bool,
    stroke_sel_width_px: f32,
    stroke_sel_position: editor_protocol::SelectionStrokePosition,
    stroke_sel_source: u8, // 0=FG, 1=BG, 2=Black, 3=White, 4=Custom
    stroke_sel_custom_rgb: [u8; 3],
    stroke_sel_opacity_pct: f32,
    feather_radius_input: String,
    expand_modal_open: bool,
    expand_radius_input: String,
    contract_modal_open: bool,
    contract_radius_input: String,
    save_sel_modal_open: bool,
    save_sel_name: String,
    save_sel_overwrite_id: Option<u64>,
    save_sel_mode: editor_protocol::SelectionMode,
    load_sel_modal_open: bool,
    /// `Some(id)` = saved selection channel; `None` = Active Layer Transparency.
    load_sel_saved_id: Option<u64>,
    load_sel_mode: editor_protocol::SelectionMode,
    load_sel_invert: bool,
    canvas_size_modal: CanvasSizeModalState,
    image_size_modal: ImageSizeModalState,
    ctrl_v_handled_on_press: bool,
    color_picker_open: bool,
    color_picker_target: ColorPickerTarget,
    color_picker_rgb: [u8; 3],
    quick_color: components::quick_color::QuickColorPopoverState,
    status_notice: Option<String>,
    status_is_error: bool,
    last_seen_state_rev: u64,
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
    last_window_width: u16,
    last_window_height: u16,
    last_window_maximized: bool,
    focus_seq: Arc<AtomicU64>,
    handled_focus_seq: u64,
    pending_activation_token: PendingActivationTokenSlot,
    focus_helper: WindowFocusHelper,
    plugin_bridge: fw_shell::plugin::AppPluginBridge,
    close_sent: bool,
    diag_slot: DiagnosticsSlot,
}

impl EditorEguiApp {
    fn current_scale_state(&mut self, ctx: &egui::Context) -> ScaleState {
        let scale = self
            .dpi_ctl
            .sync(ctx, self.prefs.ui_scale_pct, self.prefs.font_scale_pct)
            .clone();
        self.last_ppp = scale.effective_pixels_per_point;
        scale
    }

    fn dispatch_cmd(&self, cmd: EditorCommand) {
        let core = self.core.clone();
        let env = Envelope::new(format!("gui-{}", now_ms()), ClientKind::Gui, cmd);
        self.rt_handle.spawn(async move {
            let _ = core.dispatch(env).await;
        });
    }

    fn sync_store_state(&self) {
        let core = self.core.clone();
        self.rt_handle.spawn(async move {
            let _ = core.send_custom(EditorCoreCustom::SyncStoreState).await;
        });
    }

    fn save_config_now(&mut self) {
        self.prefs.sync_to_config(&mut self.config);
        let _ = save_editor_config(&self.config, &self.config_file_path);
    }

    fn build_font_policy(&self) -> comp_egui_kit::FontSourcePolicy {
        self.prefs.font_policy()
    }

    fn apply_config_if_dirty(&mut self, ctx: &egui::Context) {
        self.save_config_now();
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(
            f32::from(self.config.workspace.min_width_pt.max(640)),
            f32::from(self.config.workspace.min_height_pt.max(420)),
        )));
        let policy = self.build_font_policy();
        self.active_font = self
            .font_mgr
            .sync_policy(ctx, self.dpi_ctl.probe().desktop, &policy);
        set_use_svg_icons(ctx, self.prefs.use_svg_icons);
        apply_anti_aliasing(ctx, self.prefs.anti_aliasing);
        self.canvas_pipeline.update_budgets(&self.config);
    }

    fn persist_ui_state_if_enabled(&self) {
        if self.config.workspace.remember_ui_state {
            let snap = self.prefs.to_persisted_ui_state(
                &self.config,
                self.last_window_width,
                self.last_window_height,
                self.last_window_maximized,
            );
            let _ = save_editor_ui_state(&snap, &self.ui_state_file_path);
        }
    }

    fn open_save_as_dialog(&self, ctx: &egui::Context, state: &EditorState) {
        let Some(doc) = state.active_document() else {
            return;
        };
        let start_dir = doc
            .save_path
            .as_deref()
            .or(doc.path.as_deref())
            .and_then(|p| Path::new(p).parent())
            .filter(|d| d.is_dir())
            .map(Path::to_path_buf);
        let stem = doc
            .save_path
            .as_deref()
            .or(doc.path.as_deref())
            .and_then(|p| Path::new(p).file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| doc.title.trim())
            .to_owned();
        let default_name = if stem.is_empty() {
            "untitled.ora".to_owned()
        } else {
            format!("{stem}.ora")
        };
        let save_exts = editor_save_extensions();
        let export_exts = editor_export_extensions();
        let filters = vec![
            FileFilterSpec::new("OpenRaster Project (.ora)", &save_exts),
            FileFilterSpec::new("Flat Images (single layer only)", &export_exts),
        ];
        let _ = self.save_file_dialog.save_file(
            ctx,
            "Save Document As",
            start_dir,
            Some(default_name),
            filters,
        );
    }

    fn open_export_dialog(&self, ctx: &egui::Context, state: &EditorState) {
        let Some(doc) = state.active_document() else {
            return;
        };
        let start_dir = doc
            .save_path
            .as_deref()
            .or(doc.path.as_deref())
            .and_then(|p| Path::new(p).parent())
            .filter(|d| d.is_dir())
            .map(Path::to_path_buf);
        let stem = doc
            .save_path
            .as_deref()
            .or(doc.path.as_deref())
            .and_then(|p| Path::new(p).file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| doc.title.trim());
        let default_name = if stem.is_empty() {
            "export.png".to_owned()
        } else {
            format!("{stem}-export.png")
        };
        let export_exts = editor_export_extensions();
        let save_exts = editor_save_extensions();
        let filters = vec![
            FileFilterSpec::new(
                "Exported Images (PNG, JPEG, WebP, TIFF, BMP, TGA, QOI)",
                &export_exts,
            ),
            FileFilterSpec::new("OpenRaster Project (.ora)", &save_exts),
        ];
        let _ = self.export_file_dialog.save_file(
            ctx,
            "Export Flattened Image",
            start_dir,
            Some(default_name),
            filters,
        );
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

    fn begin_close_action(
        &mut self,
        ctx: &egui::Context,
        state: &EditorState,
        action: PendingCloseAction,
    ) {
        match action {
            PendingCloseAction::CloseDocs(ids) => {
                let mut dirty_ids = Vec::new();
                for id in ids {
                    if let Some(doc) = state.documents.iter().find(|d| d.id == id) {
                        if doc.dirty {
                            dirty_ids.push(id);
                        } else {
                            self.dispatch_cmd(EditorCommand::CloseDocument { doc_id: id });
                        }
                    }
                }
                if let Some(&first_dirty) = dirty_ids.first()
                    && let Some(doc) = state.documents.iter().find(|d| d.id == first_dirty)
                {
                    if state.active_doc_id != Some(first_dirty) {
                        self.dispatch_cmd(EditorCommand::SelectDocument {
                            doc_id: first_dirty,
                        });
                    }
                    self.unsaved_confirm_modal = Some(PendingUnsavedModal {
                        doc_id: first_dirty,
                        doc_title: doc.title.clone(),
                        remaining_dirty: dirty_ids.len(),
                        action: PendingCloseAction::CloseDocs(dirty_ids),
                    });
                }
            }
            PendingCloseAction::QuitApp => {
                let dirty_docs: Vec<_> = state.documents.iter().filter(|d| d.dirty).collect();
                if let Some(first) = dirty_docs.first() {
                    if state.active_doc_id != Some(first.id) {
                        self.dispatch_cmd(EditorCommand::SelectDocument { doc_id: first.id });
                    }
                    self.unsaved_confirm_modal = Some(PendingUnsavedModal {
                        doc_id: first.id,
                        doc_title: first.title.clone(),
                        remaining_dirty: dirty_docs.len(),
                        action: PendingCloseAction::QuitApp,
                    });
                } else {
                    self.close_sent = true;
                    let _ = self.quit_tx.send(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn handle_intents(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        state: &EditorState,
        intents: Vec<EditorUiIntent>,
    ) {
        for intent in intents {
            match intent {
                EditorUiIntent::Command(cmd) => {
                    // Dismiss Paste Options, Transform, Liquify, & Gradient draft when switching tools
                    if let EditorCommand::SetActiveTool { tool } = &cmd {
                        self.transform_session = None;
                        self.liquify_drag = None;
                        if *tool != EditorTool::Gradient {
                            self.gradient_draft = None;
                        }
                        if *tool != EditorTool::Move {
                            self.paste_options = None;
                        }
                    }
                    // Object selection is document-scoped and survives tool changes (Path Select
                    // needs the selected object). Clear it only when switching documents.
                    if let EditorCommand::SelectDocument { doc_id } = &cmd
                        && state.active_doc_id != Some(*doc_id)
                    {
                        clear_vector_selection(&mut self.vector_canvas);
                    }
                    if let EditorCommand::CloseDocument { doc_id } = &cmd
                        && state.active_doc_id == Some(*doc_id)
                    {
                        clear_vector_selection(&mut self.vector_canvas);
                    }
                    // Persist workspace grid/guide/snap preferences when changed via menu/shortcuts
                    let mut save_cfg = false;
                    match &cmd {
                        EditorCommand::ToggleLockGuides => {
                            self.config.workspace.guides_locked = !state.guides_locked;
                            save_cfg = true;
                        }
                        EditorCommand::ToggleSnap => {
                            self.config.workspace.snap_enabled = !state.snap_enabled;
                            save_cfg = true;
                        }
                        EditorCommand::SetSnapOptions {
                            enabled,
                            to_grid,
                            to_guides,
                            to_canvas,
                            to_layers,
                            tolerance_pt,
                        } => {
                            self.config.workspace.snap_enabled = *enabled;
                            self.config.workspace.snap_to_grid = *to_grid;
                            self.config.workspace.snap_to_guides = *to_guides;
                            self.config.workspace.snap_to_canvas = *to_canvas;
                            self.config.workspace.snap_to_layers = *to_layers;
                            self.config.workspace.snap_tolerance_pt = (*tolerance_pt).clamp(2, 24);
                            save_cfg = true;
                        }
                        EditorCommand::SetGridOptions {
                            spacing_px,
                            subdivisions,
                            style,
                            color,
                            opacity_pct,
                        } => {
                            self.config.workspace.grid_spacing_px = (*spacing_px).clamp(4, 512);
                            self.config.workspace.grid_subdivisions = (*subdivisions).clamp(1, 16);
                            self.config.workspace.grid_style = *style;
                            self.config.workspace.grid_color =
                                format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2]);
                            self.config.workspace.grid_opacity_pct = (*opacity_pct).clamp(5, 100);
                            save_cfg = true;
                        }
                        _ => {}
                    }
                    if save_cfg {
                        self.save_config_now();
                    }
                    self.dispatch_cmd(cmd);
                }
                EditorUiIntent::OpenGridOptionsModal => {
                    self.grid_options_draft = GridOptionsDraft {
                        show_grid: state.show_grid,
                        spacing_px: state.grid_spacing_px.clamp(4, 512),
                        subdivisions: state.grid_subdivisions.clamp(1, 16),
                        style: state.grid_style,
                        color: state.grid_color,
                        opacity_pct: state.grid_opacity_pct.clamp(5, 100),
                        snap_tolerance_pt: state.snap_tolerance_pt.clamp(2, 24),
                    };
                    self.grid_options_modal_open = true;
                }
                EditorUiIntent::OpenNewGuideModal => {
                    self.new_guide_orientation = GuideOrientation::Horizontal;
                    self.new_guide_unit_percent = true;
                    self.new_guide_position_input = "50".to_owned();
                    self.new_guide_modal_open = true;
                }
                EditorUiIntent::OpenFillSelectionModal => {
                    if state.active_document().is_some() {
                        self.fill_sel_modal_open = true;
                    }
                }
                EditorUiIntent::OpenStrokeSelectionModal => {
                    if state
                        .active_document()
                        .is_some_and(|d| d.selection.is_some())
                    {
                        self.stroke_sel_modal_open = true;
                    }
                }
                EditorUiIntent::OpenFeatherSelectionModal => {
                    if state
                        .active_document()
                        .is_some_and(|d| d.selection.is_some())
                    {
                        self.feather_modal_open = true;
                    }
                }
                EditorUiIntent::OpenExpandSelectionModal => {
                    if state
                        .active_document()
                        .is_some_and(|d| d.selection.is_some())
                    {
                        self.expand_modal_open = true;
                    }
                }
                EditorUiIntent::OpenContractSelectionModal => {
                    if state
                        .active_document()
                        .is_some_and(|d| d.selection.is_some())
                    {
                        self.contract_modal_open = true;
                    }
                }
                EditorUiIntent::OpenSaveSelectionModal => {
                    if let Some(doc) = state.active_document()
                        && doc.selection.is_some()
                    {
                        self.save_sel_overwrite_id = None;
                        self.save_sel_mode = editor_protocol::SelectionMode::Replace;
                        self.save_sel_name =
                            format!("Selection {}", doc.saved_selections.len() + 1);
                        self.save_sel_modal_open = true;
                    }
                }
                EditorUiIntent::OpenLoadSelectionModal => {
                    if let Some(doc) = state.active_document() {
                        self.load_sel_saved_id = doc.saved_selections.first().map(|s| s.id);
                        self.load_sel_mode = editor_protocol::SelectionMode::Replace;
                        self.load_sel_invert = false;
                        self.load_sel_modal_open = true;
                    }
                }
                EditorUiIntent::OpenCanvasSizeModal => {
                    if let Some(doc) = state.active_document() {
                        self.image_size_modal.open = false;
                        self.canvas_size_modal.open_for_doc(doc);
                    }
                }
                EditorUiIntent::OpenImageSizeModal => {
                    if let Some(doc) = state.active_document() {
                        self.canvas_size_modal.open = false;
                        self.image_size_modal.open_for_doc(doc);
                    }
                }
                EditorUiIntent::RequestCloseDocument { doc_id } => {
                    self.begin_close_action(
                        ctx,
                        state,
                        PendingCloseAction::CloseDocs(vec![doc_id]),
                    );
                }
                EditorUiIntent::RequestCloseOtherDocuments { keep_doc_id } => {
                    let ids: Vec<DocumentId> = state
                        .documents
                        .iter()
                        .filter(|d| d.id != keep_doc_id)
                        .map(|d| d.id)
                        .collect();
                    self.begin_close_action(ctx, state, PendingCloseAction::CloseDocs(ids));
                }
                EditorUiIntent::RequestCloseDocumentsToRight { doc_id } => {
                    if let Some(pos) = state.documents.iter().position(|d| d.id == doc_id) {
                        let ids: Vec<DocumentId> =
                            state.documents[pos + 1..].iter().map(|d| d.id).collect();
                        if !ids.is_empty() {
                            self.begin_close_action(ctx, state, PendingCloseAction::CloseDocs(ids));
                        }
                    }
                }
                EditorUiIntent::RequestCloseAllDocuments => {
                    let ids: Vec<DocumentId> = state.documents.iter().map(|d| d.id).collect();
                    self.begin_close_action(ctx, state, PendingCloseAction::CloseDocs(ids));
                }
                EditorUiIntent::StartRenameTab {
                    doc_id,
                    current_title,
                } => {
                    self.rename_doc_id = Some(doc_id);
                    self.rename_doc_is_file = false;
                    self.rename_doc_input = current_title;
                    self.rename_doc_just_opened = true;
                    self.rename_doc_modal_open = true;
                }
                EditorUiIntent::StartRenameFile {
                    doc_id,
                    current_name,
                } => {
                    self.rename_doc_id = Some(doc_id);
                    self.rename_doc_is_file = true;
                    self.rename_doc_input = current_name;
                    self.rename_doc_just_opened = true;
                    self.rename_doc_modal_open = true;
                }
                EditorUiIntent::CopyDocumentPath { doc_id } => {
                    if let Some(doc) = state.documents.iter().find(|d| d.id == doc_id)
                        && let Some(path) = doc.save_path.as_deref().or(doc.path.as_deref())
                    {
                        ctx.copy_text(path.to_owned());
                        self.status_is_error = false;
                        self.status_notice = Some("Copied path to clipboard".to_owned());
                    }
                }
                EditorUiIntent::DuplicateDocumentRequested { doc_id } => {
                    self.dispatch_cmd(EditorCommand::DuplicateDocument {
                        doc_id,
                        title: None,
                    });
                    self.fit_requested = true;
                }
                EditorUiIntent::OpenNewDocModal => {
                    self.new_doc_title.clear();
                    self.new_doc_width = self.config.workspace.default_doc_width.clamp(16, 16_384);
                    self.new_doc_height =
                        self.config.workspace.default_doc_height.clamp(16, 16_384);
                    self.new_doc_bg = None;
                    self.new_doc_paste_clipboard = false;
                    self.new_doc_source_input.clear();
                    self.probe_clipboard_for_new_doc();
                    self.new_doc_modal_open = true;
                }
                EditorUiIntent::OpenNewLayerModal => {
                    if let Some(doc) = state.active_document() {
                        self.new_layer_name = format!("Layer {}", doc.layers.len() + 1);
                        self.new_layer_blend = BlendMode::Normal;
                        self.new_layer_opacity_pct = 100.0;
                        self.new_layer_clipped = false;
                        self.new_layer_modal_open = true;
                    }
                }
                EditorUiIntent::OpenFileDialog => {
                    let filters: Vec<FileFilterSpec> = editor_dialog_filter_groups()
                        .into_iter()
                        .map(|(label, exts)| FileFilterSpec::new(label, &exts))
                        .collect();
                    let _ = self.open_file_dialog.open_files(
                        ctx,
                        "Open Image or Project",
                        None,
                        filters,
                    );
                }
                EditorUiIntent::ImportLayerDialog => {
                    let exts = editor_open_extensions();
                    let filters = vec![FileFilterSpec::new("Supported Images & Projects", &exts)];
                    let _ = self.import_layer_dialog.open_files(
                        ctx,
                        "Import Image as Layer",
                        None,
                        filters,
                    );
                }
                EditorUiIntent::SaveDialog => {
                    if let Some(doc) = state.active_document() {
                        if let Some(save_path) = &doc.save_path {
                            self.pending_io_path = Some((save_path.clone(), false, None));
                            self.status_is_error = false;
                            self.status_notice = Some("Saving document…".to_owned());
                            self.dispatch_cmd(EditorCommand::SaveDocument { path: None });
                        } else {
                            self.open_save_as_dialog(ctx, state);
                        }
                    }
                }
                EditorUiIntent::SaveAsDialog => {
                    self.open_save_as_dialog(ctx, state);
                }
                EditorUiIntent::ExportDialog => {
                    self.open_export_dialog(ctx, state);
                }
                EditorUiIntent::OpenSettingsDialog => {
                    self.prefs.show_settings_dialog = true;
                }
                EditorUiIntent::OpenPluginSettings => {
                    self.prefs.settings_tab = 4;
                    self.prefs.show_settings_dialog = true;
                }
                EditorUiIntent::TogglePluginPanel(uid) => {
                    let is_open = self.prefs.is_panel_open(&uid);
                    self.prefs.set_panel_open(&uid, !is_open);
                }
                EditorUiIntent::RunPluginPanelAction {
                    plugin_id,
                    action_id,
                } => {
                    if let Some(doc) = state.active_document() {
                        match copy_active_layer_to_clipboard(
                            &self.doc_store,
                            &self.clipboard_slot,
                            doc.id,
                        ) {
                            Ok((payload, layer_name)) => {
                                match encode_png_rgba8(
                                    payload.width,
                                    payload.height,
                                    &payload.rgba8,
                                ) {
                                    Ok(png_bytes) => {
                                        let snap_path = std::env::temp_dir()
                                            .join(format!("photon-editor-plugin-{}.png", now_ms()));
                                        if let Err(err) =
                                            write_bytes_atomically(&png_bytes, &snap_path)
                                        {
                                            self.status_is_error = true;
                                            self.status_notice = Some(err.to_string());
                                        } else {
                                            let repaint_ctx = ctx.clone();
                                            let context = fw_protocol::plugin::PluginActionContext {
                                                document_meta: Some(
                                                    fw_protocol::plugin::PluginDocumentMeta {
                                                        document_id: Some(doc.id.0.to_string()),
                                                        title: Some(doc.title.clone()),
                                                        width: Some(doc.width),
                                                        height: Some(doc.height),
                                                        active_layer_name: Some(layer_name),
                                                        layer_count: Some(doc.layers.len()),
                                                        ..Default::default()
                                                    },
                                                ),
                                                snapshot: Some(
                                                    fw_protocol::plugin::RegionSnapshotDescriptor {
                                                        path: snap_path,
                                                        format: "png".to_owned(),
                                                        width: payload.width,
                                                        height: payload.height,
                                                        checksum: None,
                                                        source: None,
                                                    },
                                                ),
                                                ..Default::default()
                                            };
                                            match self.plugin_bridge.invoke_action_with_params(
                                                &plugin_id,
                                                action_id,
                                                None,
                                                std::collections::BTreeMap::new(),
                                                context,
                                                Arc::new(move || repaint_ctx.request_repaint()),
                                            ) {
                                                Ok(_) => {
                                                    self.status_is_error = false;
                                                    self.status_notice =
                                                        Some("Running plugin action…".to_owned());
                                                }
                                                Err(err) => {
                                                    self.status_is_error = true;
                                                    self.status_notice =
                                                        Some(format!("Plugin error: {err}"));
                                                }
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        self.status_is_error = true;
                                        self.status_notice = Some(err.to_string());
                                    }
                                }
                            }
                            Err(err) => {
                                self.status_is_error = true;
                                self.status_notice = Some(err);
                            }
                        }
                    }
                }
                EditorUiIntent::SelectAllObjects => {
                    if let Some(doc) = state.active_document() {
                        let mut objects: Vec<editor_protocol::EditorObjectRef> = Vec::new();
                        let guard = self.doc_store.read().ok();
                        for layer in doc.layers.iter().rev() {
                            if !layer.visible
                                || layer.locked
                                || matches!(
                                    layer.kind,
                                    editor_protocol::LayerKind::Adjustment
                                        | editor_protocol::LayerKind::Group
                                )
                            {
                                continue;
                            }
                            match layer.kind {
                                editor_protocol::LayerKind::Vector => {
                                    let items = guard
                                        .as_ref()
                                        .and_then(|g| g.get(doc.id))
                                        .and_then(|d| {
                                            d.layers.iter().find(|l| l.meta.id == layer.id)
                                        })
                                        .and_then(|l| l.vector_data())
                                        .map(|v| v.items.clone())
                                        .unwrap_or_default();
                                    for item in items {
                                        if item.visible && !item.locked {
                                            objects.push(
                                                editor_protocol::EditorObjectRef::VectorItem {
                                                    layer_id: layer.id,
                                                    item_id: item.id,
                                                },
                                            );
                                        }
                                    }
                                }
                                editor_protocol::LayerKind::Raster
                                | editor_protocol::LayerKind::Text
                                    if layer.bounds_px.is_some() =>
                                {
                                    objects.push(editor_protocol::EditorObjectRef::Layer {
                                        layer_id: layer.id,
                                    });
                                }
                                _ => {}
                            }
                        }
                        set_selected_objects(&mut self.vector_canvas, doc.id, objects);
                    }
                }
                EditorUiIntent::DeselectObjects => {
                    clear_vector_selection(&mut self.vector_canvas);
                }
                EditorUiIntent::SelectAllPathNodes => {
                    if let Some(doc) = state.active_document() {
                        let nodes = collect_path_anchor_refs(doc, &self.doc_store);
                        set_selected_path_nodes(&mut self.vector_canvas, doc.id, nodes);
                    }
                }
                EditorUiIntent::DeselectPathNodes => {
                    clear_path_node_selection(&mut self.vector_canvas);
                }
                EditorUiIntent::PathNodeOpRequested(node_op) => {
                    let mut by_layer: std::collections::BTreeMap<
                        editor_protocol::LayerId,
                        Vec<editor_protocol::VectorPathNodeRef>,
                    > = std::collections::BTreeMap::new();
                    for node in &self.vector_canvas.selected_nodes {
                        if node.slot == 0 {
                            by_layer.entry(node.layer_id).or_default().push(*node);
                        }
                    }
                    if by_layer.is_empty() {
                        self.status_is_error = true;
                        self.status_notice =
                            Some("Select one or more path nodes with Path Select (P)".to_owned());
                    } else {
                        for (layer_id, nodes) in by_layer {
                            self.dispatch_cmd(EditorCommand::EditVectorPathNodes {
                                layer_id,
                                nodes,
                                node_op,
                            });
                        }
                        if matches!(
                            node_op,
                            editor_protocol::PathNodeOp::Delete
                                | editor_protocol::PathNodeOp::DeleteSegment
                                | editor_protocol::PathNodeOp::AddMidpoint
                                | editor_protocol::PathNodeOp::RoundCorner { .. }
                                | editor_protocol::PathNodeOp::Join
                                | editor_protocol::PathNodeOp::Break
                        ) {
                            clear_path_node_selection(&mut self.vector_canvas);
                        }
                    }
                }
                EditorUiIntent::ObjectSelectionAfterCommit(kind) => {
                    self.pending_object_selection = Some(kind);
                }
                EditorUiIntent::ResetPanelLayout => {
                    self.prefs.reset_layout();
                    self.status_notice = Some("Panel layout reset".to_owned());
                }
                EditorUiIntent::ToggleFullscreen => {
                    self.is_fullscreen = !self.is_fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
                }
                EditorUiIntent::ZoomIn => {
                    self.zoom = (self.zoom * 1.25).clamp(0.05, 32.0);
                }
                EditorUiIntent::ZoomOut => {
                    self.zoom = (self.zoom / 1.25).clamp(0.05, 32.0);
                }
                EditorUiIntent::ZoomFit => {
                    self.fit_requested = true;
                }
                EditorUiIntent::ZoomActualSize => {
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                }
                EditorUiIntent::CopyLayerRequested => {
                    if let Some(doc_id) = state.active_doc_id {
                        match copy_active_layer_to_clipboard(
                            &self.doc_store,
                            &self.clipboard_slot,
                            doc_id,
                        ) {
                            Ok((payload, layer_name)) => {
                                let _ = self.clipboard.copy_rgba_image(
                                    payload.width,
                                    payload.height,
                                    &payload.rgba8,
                                );
                                self.status_is_error = false;
                                self.status_notice = Some(format!(
                                    "Copied layer '{}' ({}×{})",
                                    layer_name, payload.width, payload.height
                                ));
                            }
                            Err(e) => {
                                self.status_is_error = true;
                                self.status_notice = Some(e);
                            }
                        }
                    }
                }
                EditorUiIntent::CopyMergedRequested => {
                    if let Some(doc_id) = state.active_doc_id {
                        match copy_merged_document_to_clipboard(
                            &self.doc_store,
                            &self.clipboard_slot,
                            doc_id,
                        ) {
                            Ok(payload) => {
                                let _ = self.clipboard.copy_rgba_image(
                                    payload.width,
                                    payload.height,
                                    &payload.rgba8,
                                );
                                self.status_is_error = false;
                                self.status_notice = Some(format!(
                                    "Copied merged ({}×{})",
                                    payload.width, payload.height
                                ));
                            }
                            Err(e) => {
                                self.status_is_error = true;
                                self.status_notice = Some(e);
                            }
                        }
                    }
                }
                EditorUiIntent::CutLayerRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(layer_id) = doc.active_layer_id
                    {
                        if doc
                            .layers
                            .iter()
                            .find(|l| l.id == layer_id)
                            .is_some_and(|l| l.locked)
                        {
                            self.status_is_error = true;
                            self.status_notice = Some("Cannot cut a locked layer".to_owned());
                            continue;
                        }
                        match copy_active_layer_to_clipboard(
                            &self.doc_store,
                            &self.clipboard_slot,
                            doc.id,
                        ) {
                            Ok((payload, layer_name)) => {
                                let _ = self.clipboard.copy_rgba_image(
                                    payload.width,
                                    payload.height,
                                    &payload.rgba8,
                                );
                                if doc.selection.is_some() {
                                    self.dispatch_cmd(EditorCommand::ClearSelectionPixels);
                                    self.status_is_error = false;
                                    self.status_notice =
                                        Some(format!("Cut selection from '{}'", layer_name));
                                } else {
                                    self.dispatch_cmd(EditorCommand::DeleteLayer { layer_id });
                                    self.status_is_error = false;
                                    self.status_notice =
                                        Some(format!("Cut layer '{}'", layer_name));
                                }
                            }
                            Err(e) => {
                                self.status_is_error = true;
                                self.status_notice = Some(e);
                            }
                        }
                    }
                }
                EditorUiIntent::PasteImageDirect {
                    width,
                    height,
                    rgba8,
                } => {
                    if set_shared_clipboard_rgba8(&self.clipboard_slot, width, height, rgba8) {
                        self.paste_from_slot_into_doc_or_new(
                            state,
                            "Pasted Image".to_owned(),
                            width,
                            height,
                            Some("Clipboard Image".to_owned()),
                            None,
                        );
                    }
                }
                EditorUiIntent::PasteIntoSelectionRequested => {
                    if let Some(clipboard_import::ClipboardProbe::Ready(img)) =
                        clipboard_import::probe_clipboard_source(
                            &mut self.clipboard,
                            &self.clipboard_slot,
                        )
                    {
                        let _ = set_shared_clipboard_rgba8(
                            &self.clipboard_slot,
                            img.width,
                            img.height,
                            img.rgba8,
                        );
                    }
                    self.dispatch_cmd(EditorCommand::PasteIntoSelection {
                        name: Some("Pasted Layer".to_owned()),
                    });
                }
                EditorUiIntent::PasteClipboardRequested { at_doc_pos } => {
                    match clipboard_import::probe_clipboard_source(
                        &mut self.clipboard,
                        &self.clipboard_slot,
                    ) {
                        Some(clipboard_import::ClipboardProbe::Ready(img)) => {
                            if set_shared_clipboard_rgba8(
                                &self.clipboard_slot,
                                img.width,
                                img.height,
                                img.rgba8,
                            ) {
                                self.paste_from_slot_into_doc_or_new(
                                    state,
                                    img.label,
                                    img.width,
                                    img.height,
                                    Some(img.source_label),
                                    at_doc_pos,
                                );
                            }
                        }
                        Some(clipboard_import::ClipboardProbe::RemoteUrl(url)) => {
                            self.status_is_error = false;
                            self.status_notice = Some("Fetching image from URL…".to_owned());
                            let rx = clipboard_import::spawn_url_image_fetch(url, ctx.clone());
                            self.pending_url_fetch = Some((
                                PendingUrlFetchTarget::PasteIntoActiveDoc { at_doc_pos },
                                rx,
                            ));
                        }
                        Some(clipboard_import::ClipboardProbe::InternalSlot { width, height }) => {
                            self.paste_from_slot_into_doc_or_new(
                                state,
                                "Pasted Layer".to_owned(),
                                width,
                                height,
                                Some("Clipboard".to_owned()),
                                at_doc_pos,
                            );
                        }
                        None => {
                            self.status_is_error = true;
                            self.status_notice = Some(
                                "Clipboard does not contain an image, file:/// path, or URL"
                                    .to_owned(),
                            );
                        }
                    }
                }
                EditorUiIntent::NewDocumentFromClipboardRequested => {
                    match clipboard_import::probe_clipboard_source(
                        &mut self.clipboard,
                        &self.clipboard_slot,
                    ) {
                        Some(clipboard_import::ClipboardProbe::Ready(img)) => {
                            if set_shared_clipboard_rgba8(
                                &self.clipboard_slot,
                                img.width,
                                img.height,
                                img.rgba8,
                            ) {
                                self.pending_paste_after_new_doc = Some((
                                    img.label,
                                    img.width,
                                    img.height,
                                    Some(img.source_label),
                                ));
                                self.dispatch_cmd(EditorCommand::NewDocument {
                                    title: Some("Clipboard".to_owned()),
                                    width: img.width.clamp(16, 16_384),
                                    height: img.height.clamp(16, 16_384),
                                });
                                self.fit_requested = true;
                            }
                        }
                        Some(clipboard_import::ClipboardProbe::RemoteUrl(url)) => {
                            self.status_is_error = false;
                            self.status_notice = Some("Fetching image from URL…".to_owned());
                            let rx = clipboard_import::spawn_url_image_fetch(url, ctx.clone());
                            self.pending_url_fetch = Some((
                                PendingUrlFetchTarget::NewDocFromImage {
                                    title: Some("Clipboard".to_owned()),
                                    width: None,
                                    height: None,
                                    background: None,
                                },
                                rx,
                            ));
                        }
                        Some(clipboard_import::ClipboardProbe::InternalSlot { width, height }) => {
                            self.pending_paste_after_new_doc = Some((
                                "Pasted Layer".to_owned(),
                                width,
                                height,
                                Some("Clipboard".to_owned()),
                            ));
                            self.dispatch_cmd(EditorCommand::NewDocument {
                                title: Some("Clipboard".to_owned()),
                                width: width.clamp(16, 16_384),
                                height: height.clamp(16, 16_384),
                            });
                            self.fit_requested = true;
                        }
                        None => {
                            self.status_is_error = true;
                            self.status_notice = Some(
                                "Clipboard does not contain an image, file:/// path, or URL"
                                    .to_owned(),
                            );
                        }
                    }
                }
                EditorUiIntent::ExpandCanvasToFitLayer { layer_id } => {
                    if let Some(doc) = state.active_document()
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == layer_id)
                        && let Some([bx0, by0, bx1, by1]) = layer.bounds_px
                    {
                        let lw = (bx1 - bx0).max(1) as u32;
                        let lh = (by1 - by0).max(1) as u32;
                        let new_w = doc.width.max(lw).clamp(16, 16_384);
                        let new_h = doc.height.max(lh).clamp(16, 16_384);
                        self.dispatch_cmd(EditorCommand::ResizeCanvas {
                            width: new_w,
                            height: new_h,
                            anchor_x: 0.0,
                            anchor_y: 0.0,
                            background: None,
                        });
                        if !layer.locked {
                            self.dispatch_cmd(EditorCommand::MoveLayer {
                                layer_id,
                                offset_x: (new_w as i32 - lw as i32) / 2,
                                offset_y: (new_h as i32 - lh as i32) / 2,
                                gesture_id: None,
                            });
                        }
                        self.fit_requested = true;
                    }
                }
                EditorUiIntent::DismissPasteOptions => {
                    self.paste_options = None;
                }
                EditorUiIntent::OpenInViewerRequested => {
                    let target = state
                        .active_document()
                        .and_then(|d| d.save_path.as_deref().or(d.path.as_deref()))
                        .map(PathBuf::from);
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageViewer"),
                    );
                    if let Err(e) = launch_editor_companion_viewer(
                        &self.config.apps.viewer,
                        target.as_deref(),
                        token.as_deref(),
                    ) {
                        self.status_is_error = true;
                        self.status_notice = Some(e);
                    }
                }
                EditorUiIntent::RevealInManagerRequested => {
                    let target = state
                        .active_document()
                        .and_then(|d| d.save_path.as_deref().or(d.path.as_deref()))
                        .map(PathBuf::from);
                    let token = self.mint_activation_token(
                        ctx,
                        frame,
                        Some("io.github.tienv2i.Photon.ImageManager"),
                    );
                    if let Err(e) = launch_editor_companion_manager(
                        &self.config.apps.manager,
                        target.as_deref(),
                        token.as_deref(),
                    ) {
                        self.status_is_error = true;
                        self.status_notice = Some(e);
                    }
                }
                EditorUiIntent::ToggleQuickColorPopover { target, anchor } => {
                    self.active_menu = None;
                    self.quick_color.toggle(target, anchor, state);
                }
                EditorUiIntent::OpenColorPicker(target) => {
                    self.color_picker_target = target;
                    self.color_picker_rgb = match target {
                        ColorPickerTarget::Foreground => {
                            [state.fg_color[0], state.fg_color[1], state.fg_color[2]]
                        }
                        ColorPickerTarget::Background => {
                            [state.bg_color[0], state.bg_color[1], state.bg_color[2]]
                        }
                        ColorPickerTarget::CanvasBackground => state
                            .active_document()
                            .and_then(|d| d.canvas_background)
                            .unwrap_or([255, 255, 255]),
                        ColorPickerTarget::NewDocBackground => {
                            self.new_doc_bg.unwrap_or([255, 255, 255])
                        }
                        ColorPickerTarget::GridColor => self.grid_options_draft.color,
                        ColorPickerTarget::CanvasSizeBackground => {
                            self.canvas_size_modal.picker_open = true;
                            self.canvas_size_modal.custom_rgb
                        }
                        ColorPickerTarget::ImageSizePadBackground => {
                            self.image_size_modal.picker_open = true;
                            self.image_size_modal.custom_rgb
                        }
                        ColorPickerTarget::GradientStop(idx) => self
                            .gradient_opts
                            .stops
                            .get(idx)
                            .map(|s| s.color)
                            .unwrap_or([state.fg_color[0], state.fg_color[1], state.fg_color[2]]),
                    };
                    self.color_picker_open = true;
                }
                EditorUiIntent::StartRenameLayer(id, cur_name) => {
                    self.rename_layer_id = Some(id);
                    self.rename_layer_input = cur_name;
                    self.rename_layer_just_opened = true;
                    self.rename_layer_modal_open = true;
                }
                EditorUiIntent::OpenLayerContextMenu { target, pos } => {
                    self.active_menu = None;
                    self.canvas_ctx_open = false;
                    if let LayerContextTarget::Layer(lid) = target
                        && let Some(doc) = state.active_document()
                        && !doc.selected_layer_ids.contains(&lid)
                    {
                        self.dispatch_cmd(EditorCommand::SelectLayers {
                            layer_ids: vec![lid],
                            active_layer_id: Some(lid),
                        });
                    }
                    self.layer_ctx_target = Some(target);
                    self.layer_ctx_anchor = pos;
                    self.layer_ctx_open = true;
                }
                EditorUiIntent::ToggleMaskViewMode { layer_id, mode } => {
                    if let Some(doc) = state.active_document()
                        && doc.layers.iter().any(|l| l.id == layer_id && l.has_mask)
                    {
                        if self.mask_view == Some((doc.id, layer_id, mode)) {
                            self.mask_view = None;
                        } else {
                            self.mask_view = Some((doc.id, layer_id, mode));
                        }
                    }
                }
                EditorUiIntent::LiveStrokeCommitted => {
                    self.sync_store_state();
                }
                EditorUiIntent::ApplyCropRequested => {
                    if let Some(rect) = self.crop_tool.rect {
                        let same_full = state
                            .active_document()
                            .is_some_and(|doc| rect == [0, 0, doc.width as i32, doc.height as i32]);
                        self.dispatch_cmd(EditorCommand::CropCanvas { rect });
                        if same_full {
                            if let Some(doc) = state.active_document() {
                                self.crop_tool
                                    .set_full_canvas_after_crop(doc.id, doc.width, doc.height);
                            }
                        } else {
                            // Wait for cropped dimensions to arrive in state, then show full new canvas.
                            self.crop_tool.post_crop_full = true;
                            self.crop_tool.drag = None;
                        }
                    }
                }
                EditorUiIntent::ResetCropRequested => {
                    if let Some(doc) = state.active_document() {
                        self.crop_tool.reset_to_init(doc.id, doc.width, doc.height);
                    }
                }
                EditorUiIntent::BeginFreeTransform { mode, target } => {
                    self.last_transform_mode = mode;
                    self.gradient_draft = None;
                    self.liquify_drag = None;
                    if let Some(doc) = state.active_document() {
                        // Preserve in-flight transform if switching modes on the same document & target
                        if let Some(sess) = self.transform_session.as_mut()
                            && sess.doc_id == doc.id
                            && sess.target == target
                        {
                            sess.switch_mode(mode);
                            self.prefs.focus_panel("tool_options");
                            continue;
                        }
                        if target == TransformTargetKind::SelectionOnly {
                            if let Some(bounds) = doc.selection.map(|s| s.bounds_px) {
                                self.transform_session =
                                    Some(TransformSession::new(doc.id, bounds, mode, target));
                                self.prefs.focus_panel("tool_options");
                            } else {
                                self.status_is_error = true;
                                self.status_notice =
                                    Some("No active selection to transform".to_owned());
                            }
                            continue;
                        }
                        let active_layer = doc
                            .active_layer_id
                            .and_then(|aid| doc.layers.iter().find(|l| l.id == aid));
                        if active_layer.is_some_and(|l| l.locked) {
                            self.status_is_error = true;
                            self.status_notice = Some("Cannot transform a locked layer".to_owned());
                            continue;
                        }
                        let bounds_opt = if doc.active_edit_target == LayerEditTarget::Mask {
                            active_layer
                                .filter(|l| l.has_mask)
                                .map(|_| [0, 0, doc.width as i32, doc.height as i32])
                        } else if let Some(sb) = doc.selection.map(|s| s.bounds_px)
                            && active_layer.is_some_and(|l| l.kind == LayerKind::Raster)
                        {
                            Some(sb)
                        } else if doc.selected_layer_ids.len() > 1 {
                            let mut u: Option<[i32; 4]> = None;
                            for lid in &doc.selected_layer_ids {
                                if let Some(b) = doc
                                    .layers
                                    .iter()
                                    .find(|l| l.id == *lid && !l.locked)
                                    .and_then(|l| l.bounds_px)
                                {
                                    u = Some(match u {
                                        None => b,
                                        Some(a) => [
                                            a[0].min(b[0]),
                                            a[1].min(b[1]),
                                            a[2].max(b[2]),
                                            a[3].max(b[3]),
                                        ],
                                    });
                                }
                            }
                            u
                        } else {
                            active_layer.and_then(|l| l.bounds_px)
                        };
                        if let Some(bounds) = bounds_opt {
                            self.transform_session =
                                Some(TransformSession::new(doc.id, bounds, mode, target));
                            self.prefs.focus_panel("tool_options");
                        } else {
                            self.status_is_error = true;
                            self.status_notice =
                                Some("Nothing to transform (layer/selection is empty)".to_owned());
                        }
                    }
                }
                EditorUiIntent::TransformAgainRequested => {
                    if let Some((spec, resample)) = self.last_transform.clone() {
                        self.dispatch_cmd(EditorCommand::CommitTransform {
                            spec,
                            resample,
                            target: TransformTargetKind::ActiveLayerOrSelection,
                        });
                    } else {
                        self.status_is_error = false;
                        self.status_notice = Some("No previous transform to repeat".to_owned());
                    }
                }
                EditorUiIntent::CommitTransformRequested => {
                    if let Some(sess) = self.transform_session.take() {
                        let spec = sess.to_transform_spec();
                        let resample = sess.resample;
                        self.last_transform = Some((spec.clone(), resample));
                        self.dispatch_cmd(EditorCommand::CommitTransform {
                            spec,
                            resample,
                            target: sess.target,
                        });
                    }
                }
                EditorUiIntent::CancelTransformRequested => {
                    self.transform_session = None;
                }
                EditorUiIntent::CommitGradientRequested => {
                    if let Some(draft) = self.gradient_draft.take() {
                        let params = self.gradient_opts.to_params(
                            draft.start,
                            draft.end,
                            state.fg_color,
                            state.bg_color,
                        );
                        self.dispatch_cmd(EditorCommand::DrawGradient { params });
                    }
                }
                EditorUiIntent::CancelGradientRequested => {
                    self.gradient_draft = None;
                }
                EditorUiIntent::PathBooleanRequested(op) => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let mut ids: Vec<editor_protocol::VectorItemId> = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .filter_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .collect();
                        if ids.len() < 2 && layer.vector_items.len() == 2 {
                            ids = layer.vector_items.iter().map(|i| i.id).collect();
                        }
                        if ids.len() >= 2 {
                            self.dispatch_cmd(EditorCommand::BooleanVectorPaths {
                                layer_id: aid,
                                item_ids: ids,
                                boolean_op: op,
                            });
                            clear_vector_selection(&mut self.vector_canvas);
                        } else {
                            self.status_is_error = true;
                            self.status_notice = Some(
                                "Select 2 or more vector items on the active layer".to_owned(),
                            );
                        }
                    }
                }
                EditorUiIntent::PathObjectToPathRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let item_id = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .rev()
                            .find_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .or_else(|| layer.vector_items.last().map(|i| i.id));
                        if let Some(item_id) = item_id
                            && let Ok(guard) = self.doc_store.read()
                            && let Some(mut item) = guard
                                .get(doc.id)
                                .and_then(|d| d.layers.iter().find(|l| l.meta.id == aid))
                                .and_then(|l| l.vector_data())
                                .and_then(|v| v.items.iter().find(|it| it.id == item_id))
                                .cloned()
                        {
                            drop(guard);
                            let (commands, closed) =
                                editor_core::vector::geometry_to_bezier_path(&item.geometry);
                            item.geometry =
                                editor_protocol::VectorGeometry::Path { commands, closed };
                            self.dispatch_cmd(EditorCommand::UpdateVectorItem {
                                layer_id: aid,
                                item,
                                gesture_id: None,
                            });
                        }
                    }
                }
                EditorUiIntent::PathStrokeToPathRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let item_id = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .rev()
                            .find_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .or_else(|| layer.vector_items.last().map(|i| i.id));
                        if let Some(item_id) = item_id {
                            self.dispatch_cmd(EditorCommand::StrokeVectorItemToPath {
                                layer_id: aid,
                                item_id,
                            });
                        }
                    }
                }
                EditorUiIntent::PathReverseRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let item_id = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .rev()
                            .find_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .or_else(|| layer.vector_items.last().map(|i| i.id));
                        if let Some(item_id) = item_id {
                            self.dispatch_cmd(EditorCommand::ReverseVectorPath {
                                layer_id: aid,
                                item_id,
                            });
                        }
                    }
                }
                EditorUiIntent::PathSimplifyRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let item_id = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .rev()
                            .find_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .or_else(|| layer.vector_items.last().map(|i| i.id));
                        if let Some(item_id) = item_id {
                            self.dispatch_cmd(EditorCommand::SimplifyVectorPath {
                                layer_id: aid,
                                item_id,
                                tolerance_px: 1.5,
                            });
                        }
                    }
                }
                EditorUiIntent::PathBlendRequested(steps) => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let mut ids: Vec<editor_protocol::VectorItemId> = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .filter_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .collect();
                        if ids.len() < 2 && layer.vector_items.len() == 2 {
                            ids = layer.vector_items.iter().map(|i| i.id).collect();
                        }
                        if ids.len() >= 2 {
                            self.dispatch_cmd(EditorCommand::BlendVectorItems {
                                layer_id: aid,
                                item_a: ids[0],
                                item_b: ids[1],
                                steps,
                            });
                        } else {
                            self.status_is_error = true;
                            self.status_notice = Some(
                                "Select 2 vector items on the active layer to blend".to_owned(),
                            );
                        }
                    }
                }
                EditorUiIntent::PathToSelectionRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let item_id = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .rev()
                            .find_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .or_else(|| layer.vector_items.last().map(|i| i.id));
                        if let Some(item_id) = item_id
                            && let Ok(guard) = self.doc_store.read()
                            && let Some(item) = guard
                                .get(doc.id)
                                .and_then(|d| d.layers.iter().find(|l| l.meta.id == aid))
                                .and_then(|l| l.vector_data())
                                .and_then(|v| v.items.iter().find(|it| it.id == item_id))
                                .cloned()
                        {
                            drop(guard);
                            let (commands, closed) =
                                editor_core::vector::geometry_to_bezier_path(&item.geometry);
                            self.dispatch_cmd(EditorCommand::ConvertPathToSelection {
                                commands,
                                closed,
                                mode: SelectionMode::Replace,
                                feather_px: 0.0,
                                anti_alias: true,
                            });
                        }
                    }
                }
                EditorUiIntent::PathStrokeWithBrushRequested => {
                    if let Some(doc) = state.active_document()
                        && let Some(aid) = doc.active_layer_id
                        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
                        && layer.kind == LayerKind::Vector
                    {
                        let item_id = self
                            .vector_canvas
                            .selected_objects
                            .iter()
                            .rev()
                            .find_map(|o| match o {
                                editor_protocol::EditorObjectRef::VectorItem {
                                    layer_id,
                                    item_id,
                                } if *layer_id == aid => Some(*item_id),
                                _ => None,
                            })
                            .or_else(|| layer.vector_items.last().map(|i| i.id));
                        if let Some(item_id) = item_id
                            && let Ok(guard) = self.doc_store.read()
                            && let Some(item) = guard
                                .get(doc.id)
                                .and_then(|d| d.layers.iter().find(|l| l.meta.id == aid))
                                .and_then(|l| l.vector_data())
                                .and_then(|v| v.items.iter().find(|it| it.id == item_id))
                                .cloned()
                        {
                            drop(guard);
                            let (cmds, closed) =
                                editor_core::vector::geometry_to_bezier_path(&item.geometry);
                            let b = &self.paint_opts.brush;
                            let params = editor_protocol::BrushStrokeParams {
                                kind: editor_protocol::BrushKind::Brush,
                                size_px: b.size_px,
                                hardness: b.hardness,
                                opacity: b.opacity,
                                flow: b.flow,
                                spacing: b.spacing,
                                rgba: state.fg_color,
                            };
                            self.dispatch_cmd(EditorCommand::StrokePathWithBrush {
                                commands: cmds,
                                closed,
                                params,
                            });
                        }
                    }
                }
                EditorUiIntent::PenCommitRequested => {
                    if self.pen_draft.anchors.len() >= 2 {
                        let item = build_pen_vector_item(
                            &self.pen_draft,
                            &self.shape_opts,
                            state.fg_color,
                            state.bg_color,
                        );
                        if let Some(doc) = state.active_document() {
                            let (command, selection) =
                                resolve_shape_output(doc, item, &self.shape_opts);
                            self.dispatch_cmd(command);
                            self.pending_object_selection = Some(selection);
                        }
                        self.pen_draft.clear();
                    }
                }
                EditorUiIntent::PenMakeSelectionRequested => {
                    if self.pen_draft.anchors.len() >= 3 {
                        let cmds = self.pen_draft.to_path_commands();
                        self.dispatch_cmd(EditorCommand::ConvertPathToSelection {
                            commands: cmds,
                            closed: true,
                            mode: SelectionMode::Replace,
                            feather_px: 0.0,
                            anti_alias: true,
                        });
                    }
                }
                EditorUiIntent::PenStrokePathRequested => {
                    if self.pen_draft.anchors.len() >= 2 {
                        let cmds = self.pen_draft.to_path_commands();
                        let b = &self.paint_opts.brush;
                        self.dispatch_cmd(EditorCommand::StrokePathWithBrush {
                            commands: cmds,
                            closed: self.pen_draft.closed,
                            params: BrushStrokeParams {
                                kind: BrushKind::Brush,
                                size_px: b.size_px,
                                hardness: b.hardness,
                                opacity: b.opacity,
                                flow: b.flow,
                                spacing: b.spacing,
                                rgba: state.fg_color,
                            },
                        });
                    }
                }
                EditorUiIntent::PenClearRequested => {
                    self.pen_draft.clear();
                }
                EditorUiIntent::OpenAdjustmentDialog(spec) => {
                    let hist = state
                        .active_doc_id
                        .and_then(|id| compute_active_layer_histogram(&self.doc_store, id));
                    self.filter_modal = None;
                    self.adjustment_modal = Some(AdjustmentModalState::new_destructive(spec, hist));
                }
                EditorUiIntent::OpenNewAdjustmentLayerDialog(spec) => {
                    let hist = state
                        .active_doc_id
                        .and_then(|id| compute_active_layer_histogram(&self.doc_store, id));
                    self.filter_modal = None;
                    self.adjustment_modal = Some(AdjustmentModalState::new_layer(spec, None, hist));
                }
                EditorUiIntent::OpenEditAdjustmentLayerDialog(layer_id) => {
                    if let Some(doc_id) = state.active_doc_id {
                        let existing_spec = self.doc_store.read().ok().and_then(|guard| {
                            guard
                                .get(doc_id)
                                .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer_id))
                                .and_then(|l| l.adjustment_spec().cloned())
                        });
                        if let Some(spec) = existing_spec {
                            let hist = compute_active_layer_histogram(&self.doc_store, doc_id);
                            self.filter_modal = None;
                            self.adjustment_modal =
                                Some(AdjustmentModalState::new_layer(spec, Some(layer_id), hist));
                        }
                    }
                }
                EditorUiIntent::OpenFilterDialog(spec) => {
                    self.adjustment_modal = None;
                    self.filter_modal = Some(FilterModalState::new(spec));
                }
                EditorUiIntent::RepeatLastFilter => {
                    if let Some(spec) = self.last_filter_spec.clone() {
                        self.dispatch_cmd(EditorCommand::ApplyFilter { spec });
                    } else {
                        self.status_is_error = false;
                        self.status_notice = Some("No previous filter to repeat".to_owned());
                    }
                }
                EditorUiIntent::ApplyAutoAdjustment(kind) => {
                    self.dispatch_cmd(EditorCommand::ApplyAutoAdjustment { kind });
                }
                EditorUiIntent::ApplyColorAdjustment(spec) => {
                    self.dispatch_cmd(EditorCommand::ApplyColorAdjustment { spec });
                }
                EditorUiIntent::ApplyFilter(spec) => {
                    self.last_filter_spec = Some(spec.clone());
                    self.dispatch_cmd(EditorCommand::ApplyFilter { spec });
                }
                EditorUiIntent::AddTextLayer { name, spec } => {
                    self.dispatch_cmd(EditorCommand::AddTextLayer { name, spec });
                }
                EditorUiIntent::UpdateTextLayer {
                    layer_id,
                    spec,
                    gesture_id,
                } => {
                    self.dispatch_cmd(EditorCommand::UpdateTextLayer {
                        layer_id,
                        spec,
                        gesture_id,
                    });
                }
                EditorUiIntent::AddAdjustmentLayer { name, spec } => {
                    self.dispatch_cmd(EditorCommand::AddAdjustmentLayer { name, spec });
                }
                EditorUiIntent::UpdateAdjustmentLayer {
                    layer_id,
                    spec,
                    gesture_id,
                } => {
                    self.dispatch_cmd(EditorCommand::UpdateAdjustmentLayer {
                        layer_id,
                        spec,
                        gesture_id,
                    });
                }
                EditorUiIntent::AlignLayers { kind, reference } => {
                    let layer_ids = state
                        .active_document()
                        .map(|d| d.selected_layer_ids.clone())
                        .unwrap_or_default();
                    self.dispatch_cmd(EditorCommand::AlignLayers {
                        layer_ids,
                        kind,
                        reference,
                    });
                }
                EditorUiIntent::DistributeLayers { kind, reference } => {
                    let layer_ids = state
                        .active_document()
                        .map(|d| d.selected_layer_ids.clone())
                        .unwrap_or_default();
                    self.dispatch_cmd(EditorCommand::DistributeLayers {
                        layer_ids,
                        kind,
                        reference,
                    });
                }
                EditorUiIntent::DistributeLayerSpacing { axis, gap_px } => {
                    let layer_ids = state
                        .active_document()
                        .map(|d| d.selected_layer_ids.clone())
                        .unwrap_or_default();
                    self.dispatch_cmd(EditorCommand::DistributeLayerSpacing {
                        layer_ids,
                        axis,
                        gap_px,
                        key_layer_id: None,
                    });
                }
                EditorUiIntent::SetLayerPosition {
                    layer_id,
                    anchor_x,
                    anchor_y,
                    x,
                    y,
                } => {
                    self.dispatch_cmd(EditorCommand::SetLayerPosition {
                        layer_id,
                        anchor_x,
                        anchor_y,
                        x,
                        y,
                    });
                }
                EditorUiIntent::QuitApp => {
                    self.begin_close_action(ctx, state, PendingCloseAction::QuitApp);
                }
                EditorUiIntent::Notice(msg) => {
                    self.status_is_error = false;
                    self.status_notice = Some(msg);
                }
            }
        }
    }

    fn handle_shortcuts(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        state: &EditorState,
    ) {
        // All TextEdits in Editor live inside modals (`has_modal_open()`), so do NOT let stale
        // egui focus on a sidebar Button / Slider / ComboBox block global Photoshop shortcuts!
        if self.has_modal_open() {
            return;
        }
        let wants_kb = ctx.egui_wants_keyboard_input();
        let mut intents = Vec::new();
        ctx.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            let shift = i.modifiers.shift;
            let alt = i.modifiers.alt;
            let no_mods = !ctrl && !shift && !alt;

            // Check egui's synthesized clipboard events (`Event::Copy`, `Event::Cut`, `Event::Paste`,
            // and `Event::PasteImage`). On Linux, `egui-winit 0.37` consumes Ctrl+V and emits
            // `Event::Paste(text)` when clipboard holds text OR `Event::PasteImage(Arc<ColorImage>)`
            // when clipboard holds an image without text — never forwarding `Key::V`!
            let mut has_copy_evt = false;
            let mut has_cut_evt = false;
            let mut has_paste_evt = false;
            let mut pasted_image: Option<(u32, u32, Vec<u8>)> = None;
            for ev in &i.events {
                match ev {
                    egui::Event::Copy => has_copy_evt = true,
                    egui::Event::Cut => has_cut_evt = true,
                    egui::Event::Paste(_) => has_paste_evt = true,
                    egui::Event::PasteImage(img) => {
                        let [w, h] = img.size;
                        if w > 0 && h > 0 {
                            let mut rgba8 = Vec::with_capacity(w * h * 4);
                            for px in &img.pixels {
                                rgba8.extend_from_slice(&px.to_array());
                            }
                            pasted_image = Some((w as u32, h as u32, rgba8));
                        } else {
                            has_paste_evt = true;
                        }
                    }
                    _ => {}
                }
            }

            // ── File shortcuts (Photoshop standard) ────────────────────────────
            if ctrl && shift && alt && i.key_pressed(Key::N) {
                intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                    name: None,
                }));
            } else if ctrl && shift && !alt && i.key_pressed(Key::N) {
                intents.push(EditorUiIntent::OpenNewLayerModal);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::N) {
                intents.push(EditorUiIntent::OpenNewDocModal);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::O) {
                intents.push(EditorUiIntent::OpenFileDialog);
            } else if ctrl && shift && alt && i.key_pressed(Key::S) {
                intents.push(EditorUiIntent::ExportDialog);
            } else if ctrl && shift && !alt && i.key_pressed(Key::S) {
                intents.push(EditorUiIntent::SaveAsDialog);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::S) {
                intents.push(EditorUiIntent::SaveDialog);
            } else if ctrl && shift && !alt && i.key_pressed(Key::E) {
                intents.push(EditorUiIntent::ExportDialog);
            } else if ctrl && alt && !shift && i.key_pressed(Key::W) {
                intents.push(EditorUiIntent::RequestCloseAllDocuments);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::W) {
                if let Some(doc_id) = state.active_doc_id {
                    intents.push(EditorUiIntent::RequestCloseDocument { doc_id });
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::Q) {
                intents.push(EditorUiIntent::QuitApp);
            }
            // ── Edit / History / Clipboard / Image (Photoshop standard) ────────
            else if ctrl && alt && !shift && i.key_pressed(Key::C) {
                intents.push(EditorUiIntent::OpenCanvasSizeModal);
            } else if ctrl && alt && !shift && i.key_pressed(Key::I) {
                intents.push(EditorUiIntent::OpenImageSizeModal);
            } else if (ctrl && shift && !alt && i.key_pressed(Key::Z))
                || (ctrl && !shift && !alt && i.key_pressed(Key::Y))
            {
                intents.push(EditorUiIntent::Command(EditorCommand::Redo));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::Z) {
                intents.push(EditorUiIntent::Command(EditorCommand::Undo));
            } else if ctrl && shift && !alt && i.key_pressed(Key::C) {
                intents.push(EditorUiIntent::CopyMergedRequested);
            } else if (ctrl && !shift && !alt && i.key_pressed(Key::C)) || (has_copy_evt && !shift)
            {
                intents.push(EditorUiIntent::CopyLayerRequested);
            } else if (ctrl && !shift && !alt && i.key_pressed(Key::X)) || has_cut_evt {
                intents.push(EditorUiIntent::CutLayerRequested);
            } else if ctrl && shift && alt && i.key_pressed(Key::V) {
                // Photoshop: Edit > Paste Special > Paste Into
                self.ctrl_v_handled_on_press = true;
                intents.push(EditorUiIntent::PasteIntoSelectionRequested);
            } else if ctrl && shift && !alt && i.key_pressed(Key::V) {
                // Photoshop: Edit > Paste Special > Paste in Place
                self.ctrl_v_handled_on_press = true;
                intents.push(EditorUiIntent::PasteClipboardRequested {
                    at_doc_pos: Some([0, 0]),
                });
            } else if let Some((w, h, rgba8)) = pasted_image {
                // Photoshop: Edit > Paste (Ctrl+V with OS image on clipboard)
                self.ctrl_v_handled_on_press = true;
                intents.push(EditorUiIntent::PasteImageDirect {
                    width: w,
                    height: h,
                    rgba8,
                });
            } else if (ctrl && !shift && !alt && i.key_pressed(Key::V)) || has_paste_evt {
                // Photoshop: Edit > Paste (Ctrl+V with text/URL/file:/// or internal clipboard)
                self.ctrl_v_handled_on_press = true;
                intents.push(EditorUiIntent::PasteClipboardRequested { at_doc_pos: None });
            } else if i.key_released(Key::V) {
                if self.ctrl_v_handled_on_press {
                    self.ctrl_v_handled_on_press = false;
                } else if ctrl && !shift && !alt {
                    // Fallback when egui-winit swallowed Ctrl+V key-down without emitting Paste/PasteImage
                    intents.push(EditorUiIntent::PasteClipboardRequested { at_doc_pos: None });
                }
            } else if ctrl && !shift && !alt && (i.key_pressed(Key::K) || i.key_pressed(Key::Comma))
            {
                intents.push(EditorUiIntent::OpenSettingsDialog);
            }
            // ── Layer & Selection shortcuts (Photoshop standard) ───────────────
            else if ctrl && shift && !alt && i.key_pressed(Key::A) {
                intents.push(EditorUiIntent::SelectAllObjects);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::A) {
                intents.push(EditorUiIntent::Command(EditorCommand::SelectAll));
            } else if ctrl && shift && !alt && i.key_pressed(Key::D) {
                intents.push(EditorUiIntent::Command(EditorCommand::Reselect));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::D) {
                intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
            } else if ctrl && shift && !alt && i.key_pressed(Key::I) {
                intents.push(EditorUiIntent::Command(EditorCommand::InvertSelection));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::I) {
                if let Some(doc) = state.active_document()
                    && doc.active_edit_target == LayerEditTarget::Mask
                    && let Some(layer_id) = doc.active_layer_id
                    && doc.layers.iter().any(|l| l.id == layer_id && l.has_mask)
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::InvertLayerMask {
                        layer_id,
                    }));
                }
            } else if !ctrl && shift && !alt && i.key_pressed(Key::F5) {
                if state.active_document().is_some() {
                    intents.push(EditorUiIntent::OpenFillSelectionModal);
                }
            } else if !ctrl && shift && !alt && i.key_pressed(Key::F6) {
                if state
                    .active_document()
                    .is_some_and(|d| d.selection.is_some())
                {
                    intents.push(EditorUiIntent::OpenFeatherSelectionModal);
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::H) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleSelectionEdges));
            } else if !ctrl && !shift && alt && i.key_pressed(Key::Backspace) {
                let c = state.fg_color;
                intents.push(EditorUiIntent::Command(EditorCommand::FillSelection {
                    rgba: [c[0], c[1], c[2], 255],
                }));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::Backspace) {
                let c = state.bg_color;
                intents.push(EditorUiIntent::Command(EditorCommand::FillSelection {
                    rgba: [c[0], c[1], c[2], 255],
                }));
            } else if ctrl && shift && !alt && i.key_pressed(Key::J) {
                if state
                    .active_document()
                    .is_some_and(|d| d.selection.is_some())
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::LayerViaCut));
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::J) {
                if let Some(doc) = state.active_document() {
                    if doc.selection.is_some() {
                        intents.push(EditorUiIntent::Command(EditorCommand::LayerViaCopy));
                    } else if let Some(layer_id) = doc.active_layer_id {
                        intents.push(EditorUiIntent::Command(EditorCommand::DuplicateLayer {
                            layer_id,
                        }));
                    }
                }
            } else if ctrl && alt && !shift && i.key_pressed(Key::G) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(pos) = doc.layers.iter().position(|l| l.id == layer_id)
                {
                    let layer = &doc.layers[pos];
                    if pos > 0 || layer.clipped_to_below {
                        intents.push(EditorUiIntent::Command(EditorCommand::SetLayerClipped {
                            layer_id,
                            clipped: !layer.clipped_to_below,
                        }));
                    }
                }
            } else if no_mods && i.key_pressed(Key::Backslash) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && doc.layers.iter().any(|l| l.id == layer_id && l.has_mask)
                {
                    intents.push(EditorUiIntent::ToggleMaskViewMode {
                        layer_id,
                        mode: MaskViewMode::Rubylith,
                    });
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::Slash) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(layer) = doc.layers.iter().find(|l| l.id == layer_id)
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerLocked {
                        layer_id,
                        locked: !layer.locked,
                    }));
                }
            } else if no_mods && i.key_pressed(Key::Slash) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(layer) = doc.layers.iter().find(|l| l.id == layer_id)
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerAlphaLock {
                        layer_id,
                        alpha_lock: !layer.alpha_lock,
                    }));
                }
            } else if ctrl && shift && !alt && i.key_pressed(Key::CloseBracket) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && doc.layers.len() > 1
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id,
                        new_index: doc.layers.len() - 1,
                    }));
                }
            } else if ctrl && shift && !alt && i.key_pressed(Key::OpenBracket) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && doc.layers.len() > 1
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id,
                        new_index: 0,
                    }));
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::CloseBracket) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(pos) = doc.layers.iter().position(|l| l.id == layer_id)
                    && pos + 1 < doc.layers.len()
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id,
                        new_index: pos + 1,
                    }));
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::OpenBracket) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(pos) = doc.layers.iter().position(|l| l.id == layer_id)
                    && pos > 0
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id,
                        new_index: pos - 1,
                    }));
                }
            } else if alt && !ctrl && !shift && i.key_pressed(Key::CloseBracket) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(pos) = doc.layers.iter().position(|l| l.id == layer_id)
                    && pos + 1 < doc.layers.len()
                {
                    let next_id = doc.layers[pos + 1].id;
                    intents.push(EditorUiIntent::Command(EditorCommand::SelectLayers {
                        layer_ids: vec![next_id],
                        active_layer_id: Some(next_id),
                    }));
                }
            } else if alt && !ctrl && !shift && i.key_pressed(Key::OpenBracket) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(pos) = doc.layers.iter().position(|l| l.id == layer_id)
                    && pos > 0
                {
                    let prev_id = doc.layers[pos - 1].id;
                    intents.push(EditorUiIntent::Command(EditorCommand::SelectLayers {
                        layer_ids: vec![prev_id],
                        active_layer_id: Some(prev_id),
                    }));
                }
            } else if no_mods
                && state.active_tool != EditorTool::PathSelect
                && !(state.active_tool == EditorTool::Pen && self.pen_draft.is_active())
                && self.transform_session.is_none()
                && self.selection_drag.is_none()
                && (i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
            {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && doc
                        .layers
                        .iter()
                        .find(|l| l.id == layer_id)
                        .is_some_and(|l| !l.locked)
                {
                    if doc.selection.is_some() {
                        intents.push(EditorUiIntent::Command(EditorCommand::ClearSelectionPixels));
                    } else if doc.layers.len() > 1 {
                        intents.push(EditorUiIntent::Command(EditorCommand::DeleteLayer {
                            layer_id,
                        }));
                    }
                }
            }
            // ── Paint tool shortcuts: `[`/`]` (Size/Hardness) & `0..9` (Opacity/Flow) ──
            else if !ctrl
                && !alt
                && matches!(state.active_tool, EditorTool::Brush | EditorTool::Eraser)
                && (i.key_pressed(Key::OpenBracket) || i.key_pressed(Key::CloseBracket))
            {
                let is_close = i.key_pressed(Key::CloseBracket);
                if let Some(opts) = self.paint_opts.active_brush_mut(state.active_tool) {
                    if shift {
                        let delta = if is_close { 0.10 } else { -0.10 };
                        opts.hardness = (opts.hardness + delta).clamp(0.0, 1.0);
                    } else {
                        opts.step_size(is_close);
                    }
                    self.brush_canvas.hud_preview_until = Some(i.time + 0.6);
                }
            } else if !ctrl
                && !alt
                && !shift
                && state.active_tool == EditorTool::Liquify
                && (i.key_pressed(Key::OpenBracket) || i.key_pressed(Key::CloseBracket))
            {
                let step = if i.key_pressed(Key::CloseBracket) {
                    6.0
                } else {
                    -6.0
                };
                self.liquify_opts.radius_px =
                    (self.liquify_opts.radius_px + step).clamp(4.0, 400.0);
            } else if !ctrl
                && !alt
                && !shift
                && matches!(state.active_tool, EditorTool::Pen | EditorTool::Shape)
                && (i.key_pressed(Key::OpenBracket) || i.key_pressed(Key::CloseBracket))
            {
                let is_inc = i.key_pressed(Key::CloseBracket);
                let cur = self.shape_opts.stroke_width_px;
                let step = if cur < 10.0 {
                    1.0
                } else if cur < 32.0 {
                    2.0
                } else {
                    4.0
                };
                self.shape_opts.stroke_width_px =
                    (cur + if is_inc { step } else { -step }).clamp(0.5, 256.0);
                if is_inc {
                    self.shape_opts.stroke_enabled = true;
                }
            } else if !ctrl
                && !alt
                && matches!(state.active_tool, EditorTool::Brush | EditorTool::Eraser)
                && let Some(digit) = [
                    (Key::Num0, 0u8),
                    (Key::Num1, 1),
                    (Key::Num2, 2),
                    (Key::Num3, 3),
                    (Key::Num4, 4),
                    (Key::Num5, 5),
                    (Key::Num6, 6),
                    (Key::Num7, 7),
                    (Key::Num8, 8),
                    (Key::Num9, 9),
                ]
                .into_iter()
                .find_map(|(k, d)| i.key_pressed(k).then_some(d))
            {
                if let Some(opts) = self.paint_opts.active_brush_mut(state.active_tool) {
                    let now = i.time;
                    let pct = if let Some((prev_d, prev_t)) = self.opacity_digit_buf
                        && (now - prev_t) <= 0.4
                    {
                        self.opacity_digit_buf = None;
                        prev_d * 10 + digit
                    } else {
                        self.opacity_digit_buf = Some((digit, now));
                        if digit == 0 { 100 } else { digit * 10 }
                    };
                    if shift {
                        opts.flow = (f32::from(pct.max(1)) / 100.0).clamp(0.01, 1.0);
                    } else {
                        opts.opacity = (f32::from(pct) / 100.0).clamp(0.0, 1.0);
                    }
                }
            }
            // ── View / Zoom / Guides (Photoshop standard: Ctrl+0/1/+/- & plain 0/1/+/-) ─
            else if (ctrl && !shift && !alt && i.key_pressed(Key::Num0))
                || (no_mods && i.key_pressed(Key::Num0))
            {
                intents.push(EditorUiIntent::ZoomFit);
            } else if (ctrl && !shift && !alt && i.key_pressed(Key::Num1))
                || (no_mods && i.key_pressed(Key::Num1))
            {
                intents.push(EditorUiIntent::ZoomActualSize);
            } else if !alt && (i.key_pressed(Key::Equals) || i.key_pressed(Key::Plus)) {
                intents.push(EditorUiIntent::ZoomIn);
            } else if !alt && i.key_pressed(Key::Minus) {
                intents.push(EditorUiIntent::ZoomOut);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::R) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleRulers));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::Semicolon) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides));
            } else if ctrl && alt && !shift && i.key_pressed(Key::Semicolon) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleLockGuides));
            } else if ctrl && shift && !alt && i.key_pressed(Key::Semicolon) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleSnap));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::Quote) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleGrid));
            } else if ctrl && !alt && i.key_pressed(Key::Tab) {
                if state.documents.len() > 1
                    && let Some(cur_id) = state.active_doc_id
                    && let Some(idx) = state.documents.iter().position(|d| d.id == cur_id)
                {
                    let len = state.documents.len();
                    let next_idx = if shift {
                        (idx + len - 1) % len
                    } else {
                        (idx + 1) % len
                    };
                    intents.push(EditorUiIntent::Command(EditorCommand::SelectDocument {
                        doc_id: state.documents[next_idx].id,
                    }));
                }
            } else if no_mods && i.key_pressed(Key::F7) {
                self.prefs
                    .set_panel_open("layers", !self.prefs.is_panel_open("layers"));
            } else if no_mods && i.key_pressed(Key::F11) {
                intents.push(EditorUiIntent::ToggleFullscreen);
            }
            // ── Tools & Colors (Photoshop standard) ────────────────────────────
            else if no_mods && i.key_pressed(Key::V) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::ObjectSelect,
                }));
            } else if no_mods && i.key_pressed(Key::M) {
                let tool = self
                    .last_tool_per_group
                    .get("grp-marquee")
                    .copied()
                    .unwrap_or(EditorTool::SelectRect);
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool,
                }));
            } else if no_mods && i.key_pressed(Key::L) {
                let tool = self
                    .last_tool_per_group
                    .get("grp-lasso")
                    .copied()
                    .unwrap_or(EditorTool::SelectLasso);
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool,
                }));
            } else if no_mods && i.key_pressed(Key::W) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::SelectMagicWand,
                }));
            } else if no_mods && !wants_kb && i.key_pressed(Key::C) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Crop,
                }));
            } else if no_mods && i.key_pressed(Key::B) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Brush,
                }));
            } else if no_mods && i.key_pressed(Key::E) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Eraser,
                }));
            } else if no_mods && !wants_kb && i.key_pressed(Key::G) {
                let target_tool = self
                    .last_tool_per_group
                    .get("grp-fill")
                    .copied()
                    .unwrap_or(EditorTool::PaintBucket);
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: target_tool,
                }));
            } else if !ctrl && shift && !alt && !wants_kb && i.key_pressed(Key::X) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Liquify,
                }));
            } else if no_mods && i.key_pressed(Key::I) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Eyedropper,
                }));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::T) {
                intents.push(EditorUiIntent::BeginFreeTransform {
                    mode: TransformMode::Free,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                });
            } else if ctrl && shift && !alt && i.key_pressed(Key::T) {
                intents.push(EditorUiIntent::TransformAgainRequested);
            } else if ctrl && !shift && !alt && i.key_pressed(Key::M) {
                intents.push(EditorUiIntent::OpenAdjustmentDialog(
                    AdjustmentSpec::default_curves(),
                ));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::U) {
                intents.push(EditorUiIntent::OpenAdjustmentDialog(
                    AdjustmentSpec::HueSaturation {
                        hue: 0.0,
                        saturation: 0.0,
                        lightness: 0.0,
                        colorize: false,
                    },
                ));
            } else if ctrl && shift && !alt && i.key_pressed(Key::U) {
                intents.push(EditorUiIntent::ApplyColorAdjustment(
                    AdjustmentSpec::Desaturate,
                ));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::B) {
                intents.push(EditorUiIntent::OpenAdjustmentDialog(
                    AdjustmentSpec::ColorBalance {
                        shadows: [0.0; 3],
                        midtones: [0.0; 3],
                        highlights: [0.0; 3],
                        preserve_luminosity: true,
                    },
                ));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::G) {
                if let Some(doc) = state.active_document() {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddLayerGroup {
                        name: None,
                        member_ids: doc.selected_layer_ids.clone(),
                    }));
                }
            } else if ctrl && !shift && !alt && i.key_pressed(Key::L) {
                intents.push(EditorUiIntent::OpenAdjustmentDialog(
                    AdjustmentSpec::default_levels(),
                ));
            } else if ctrl && !shift && !alt && i.key_pressed(Key::F) {
                intents.push(EditorUiIntent::RepeatLastFilter);
            } else if ctrl && shift && !alt && i.key_pressed(Key::L) {
                intents.push(EditorUiIntent::ApplyAutoAdjustment(
                    AutoAdjustmentKind::AutoTone,
                ));
            } else if ctrl && shift && alt && i.key_pressed(Key::L) {
                intents.push(EditorUiIntent::ApplyAutoAdjustment(
                    AutoAdjustmentKind::AutoContrast,
                ));
            } else if ctrl && shift && !alt && i.key_pressed(Key::B) {
                intents.push(EditorUiIntent::ApplyAutoAdjustment(
                    AutoAdjustmentKind::AutoColor,
                ));
            } else if no_mods && i.key_pressed(Key::T) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Text,
                }));
            } else if no_mods && i.key_pressed(Key::U) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Shape,
                }));
            } else if shift && !ctrl && !alt && i.key_pressed(Key::P) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::PathSelect,
                }));
            } else if no_mods && i.key_pressed(Key::P) {
                let tool = self
                    .last_tool_per_group
                    .get("grp-path")
                    .copied()
                    .unwrap_or(EditorTool::Pen);
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool,
                }));
            } else if no_mods && i.key_pressed(Key::A) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::ObjectSelect,
                }));
            } else if no_mods && i.key_pressed(Key::H) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Hand,
                }));
            } else if no_mods && i.key_pressed(Key::Z) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Zoom,
                }));
            } else if no_mods && i.key_pressed(Key::Q) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleQuickMask));
            } else if no_mods && i.key_pressed(Key::X) {
                intents.push(EditorUiIntent::Command(EditorCommand::SwapColors));
            } else if no_mods && i.key_pressed(Key::D) {
                intents.push(EditorUiIntent::Command(EditorCommand::ResetColors));
            } else if no_mods && i.key_pressed(Key::F2) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(layer) = doc.layers.iter().find(|l| l.id == layer_id)
                {
                    intents.push(EditorUiIntent::StartRenameLayer(
                        layer.id,
                        layer.name.clone(),
                    ));
                }
            }
            // ── Arrow key layer nudge (Move tool: 1px, Shift+Arrow: 10px) ──────
            else if !ctrl && !alt && state.active_tool == EditorTool::Move {
                let step = if shift { 10 } else { 1 };
                let (dx, dy) = if i.key_pressed(Key::ArrowLeft) {
                    (-step, 0)
                } else if i.key_pressed(Key::ArrowRight) {
                    (step, 0)
                } else if i.key_pressed(Key::ArrowUp) {
                    (0, -step)
                } else if i.key_pressed(Key::ArrowDown) {
                    (0, step)
                } else {
                    (0, 0)
                };
                if (dx != 0 || dy != 0)
                    && let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                    && let Some(layer) = doc.layers.iter().find(|l| l.id == layer_id)
                    && !layer.locked
                {
                    if doc.selection.is_some() {
                        intents.push(EditorUiIntent::Command(EditorCommand::MoveSelectedPixels {
                            dx,
                            dy,
                            gesture_id: None,
                        }));
                    } else {
                        intents.push(EditorUiIntent::Command(EditorCommand::MoveLayer {
                            layer_id,
                            offset_x: layer.offset_x.saturating_add(dx),
                            offset_y: layer.offset_y.saturating_add(dy),
                            gesture_id: None,
                        }));
                    }
                }
            }
            // ── Arrow key selection outline nudge (any Selection tool: 1px, Shift+Arrow: 10px) ──
            else if !ctrl
                && !alt
                && matches!(
                    state.active_tool,
                    EditorTool::SelectRect
                        | EditorTool::SelectEllipse
                        | EditorTool::SelectLasso
                        | EditorTool::SelectPolyLasso
                        | EditorTool::SelectMagneticLasso
                        | EditorTool::SelectMagicWand
                )
            {
                let step = if shift { 10 } else { 1 };
                let (dx, dy) = if i.key_pressed(Key::ArrowLeft) {
                    (-step, 0)
                } else if i.key_pressed(Key::ArrowRight) {
                    (step, 0)
                } else if i.key_pressed(Key::ArrowUp) {
                    (0, -step)
                } else if i.key_pressed(Key::ArrowDown) {
                    (0, step)
                } else {
                    (0, 0)
                };
                if (dx != 0 || dy != 0)
                    && state
                        .active_document()
                        .is_some_and(|d| d.selection.is_some())
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::OffsetSelection {
                        dx,
                        dy,
                    }));
                }
            }
            // ── Crop Tool shortcuts (Enter = Apply, Esc = Reset/Exit, Arrows = Nudge) ──
            else if state.active_tool == EditorTool::Crop && !wants_kb {
                if no_mods && i.key_pressed(Key::Enter) {
                    if self.crop_tool.rect.is_some() {
                        intents.push(EditorUiIntent::ApplyCropRequested);
                    }
                } else if no_mods && i.key_pressed(Key::Escape) {
                    if self.crop_tool.rect.is_some() {
                        intents.push(EditorUiIntent::ResetCropRequested);
                    } else {
                        intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                            tool: EditorTool::ObjectSelect,
                        }));
                    }
                } else if !ctrl && !alt {
                    let step = if shift { 10 } else { 1 };
                    let (dx, dy) = if i.key_pressed(Key::ArrowLeft) {
                        (-step, 0)
                    } else if i.key_pressed(Key::ArrowRight) {
                        (step, 0)
                    } else if i.key_pressed(Key::ArrowUp) {
                        (0, -step)
                    } else if i.key_pressed(Key::ArrowDown) {
                        (0, step)
                    } else {
                        (0, 0)
                    };
                    if (dx != 0 || dy != 0)
                        && let Some(doc) = state.active_document()
                    {
                        self.crop_tool.nudge(dx, dy, doc.width, doc.height);
                    }
                }
            }
        });
        self.handle_intents(ctx, frame, state, intents);
    }

    fn has_modal_open(&self) -> bool {
        self.prefs.show_settings_dialog
            || self.new_doc_modal_open
            || self.new_layer_modal_open
            || self.rename_layer_modal_open
            || self.rename_doc_modal_open
            || self.grid_options_modal_open
            || self.new_guide_modal_open
            || self.feather_modal_open
            || self.fill_sel_modal_open
            || self.stroke_sel_modal_open
            || self.expand_modal_open
            || self.contract_modal_open
            || self.save_sel_modal_open
            || self.load_sel_modal_open
            || self.adjustment_modal.is_some()
            || self.filter_modal.is_some()
            || self.canvas_size_modal.open
            || self.image_size_modal.open
            || self.unsaved_confirm_modal.is_some()
            || self.color_picker_open
            || self.flatten_confirm_modal.is_some()
            || self.open_file_dialog.is_open()
            || self.import_layer_dialog.is_open()
            || self.save_file_dialog.is_open()
            || self.export_file_dialog.is_open()
            || self.companion_app_dialog.is_open()
            || self.custom_font_dialog.is_open()
            || self.install_plugin_dialog.is_open()
    }

    fn render_canvas_size_modal(
        &mut self,
        ctx: &egui::Context,
        state: &EditorState,
        semantics: &mut SemanticCollector,
        all_intents: &mut Vec<EditorUiIntent>,
    ) {
        let Some(doc) = state.active_document() else {
            self.canvas_size_modal.open = false;
            return;
        };
        let pal = active_palette(ctx);
        let modal = &mut self.canvas_size_modal;
        let [pw, ph] = modal.binding.pixel_size();
        let target_w = pw.clamp(16, 16_384);
        let target_h = ph.clamp(16, 16_384);
        let resolved_bg = modal.resolved_background(doc.canvas_background);
        let can_confirm = !modal.binding.ratio_invalid
            && ((target_w, target_h) != (doc.width, doc.height) || resolved_bg.is_some());

        let live_preview = modal.live_preview;
        let live_preview_btn = DialogFooterButton::new(
            DialogAction::Extra(1),
            "Live Preview",
            ButtonVariant::Secondary,
        )
        .with_icon(Some(if live_preview {
            Icon::Eye
        } else {
            Icon::EyeOff
        }))
        .with_selected(live_preview);
        let apply_btn = DialogFooterButton::new(DialogAction::Ok, "Apply", ButtonVariant::Primary)
            .with_enabled(can_confirm);
        let cancel_btn =
            DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary);
        let footer = DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn]);

        let mut open = true;
        let out = modal_dialog_with_footer_opts(
            ctx,
            "Canvas Size",
            420.0,
            &mut open,
            &footer,
            ModalDialogOptions {
                id_salt: Some("editor_canvas_size_modal"),
                fixed_height: None,
                auto_fit_height: true,
                transparent_backdrop: true,
            },
            |ui| {
                setting_row(ui, "Current", |ui, _ctrl_w| {
                    ui.label(
                        egui::RichText::new(format!("{} × {} px", doc.width, doc.height))
                            .color(pal.text_secondary),
                    );
                });

                let mut size_nodes: Vec<SizeBindingNode> = Vec::new();
                ui.push_id("editor_canvas_size_binding", |ui| {
                    width_height_ratio(ui, &mut modal.binding, &mut size_nodes);
                });
                for node in size_nodes {
                    semantics.push_node(
                        format!("editor-canvas-size-{}", node.id),
                        node.role,
                        node.label,
                        Some(node.rect),
                        node.enabled,
                        node.selected,
                        Some(node.value),
                    );
                }

                ui.add_space(4.0);
                let src_dims = [doc.width.max(1), doc.height.max(1)];
                let presets_1024 = lora_presets_for(1024, Some(src_dims));
                let presets_768 = lora_presets_for(768, Some(src_dims));
                let active_ratio = (!modal.binding.blank
                    && modal.binding.locks.is_locked(SizeField::Ratio))
                .then_some(modal.binding.ratio.max(1e-4));
                let preset_label = if let Some(r) = active_ratio {
                    RATIO_PRESETS
                        .iter()
                        .find(|(_, pr)| (*pr - r).abs() < 1e-3)
                        .map(|(lbl, _)| format!("{lbl} · {target_w}×{target_h}"))
                        .unwrap_or_else(|| format!("{} · {target_w}×{target_h}", format_ratio(r)))
                } else if let Some(p) = presets_1024
                    .iter()
                    .chain(presets_768.iter())
                    .find(|p| p.width == target_w && p.height == target_h)
                {
                    format!("{} · {}×{}", p.label, p.width, p.height)
                } else if (target_w, target_h) != (doc.width, doc.height) {
                    format!("Custom · {target_w}×{target_h}")
                } else {
                    "Free".to_owned()
                };

                setting_row(ui, "Preset", |ui, ctrl_w| {
                    let combo = egui::ComboBox::from_id_salt("editor_canvas_size_preset")
                        .width(ctrl_w)
                        .truncate()
                        .selected_text(&preset_label)
                        .show_ui(ui, |ui| {
                            let is_free = active_ratio.is_none();
                            if ui.selectable_label(is_free, "Free").clicked()
                                && modal.binding.locks.is_locked(SizeField::Ratio)
                            {
                                modal.binding.toggle_lock(SizeField::Ratio);
                            }
                            for (lbl, r) in RATIO_PRESETS {
                                let [pw_r, ph_r] = fit_ratio_to_grid(r, src_dims);
                                let selected =
                                    active_ratio.is_some_and(|cur| (cur - r).abs() < 1e-3);
                                if ui
                                    .selectable_label(selected, format!("{lbl} · {pw_r}×{ph_r}"))
                                    .clicked()
                                {
                                    if !modal.binding.locks.is_locked(SizeField::Ratio) {
                                        if modal.binding.locks.locked_count() >= 2 {
                                            modal.binding.toggle_lock(SizeField::Height);
                                        }
                                        modal.binding.toggle_lock(SizeField::Ratio);
                                    }
                                    modal.binding.set_ratio_value(r);
                                    modal.binding.set_pixels_preserving_ratio(
                                        pw_r.clamp(16, 16_384),
                                        ph_r.clamp(16, 16_384),
                                        false,
                                    );
                                }
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new("LoRA 1024")
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            );
                            for p in &presets_1024 {
                                let selected = p.width == target_w && p.height == target_h;
                                if ui
                                    .selectable_label(
                                        selected,
                                        format!("{} · {}×{}", p.label, p.width, p.height),
                                    )
                                    .clicked()
                                {
                                    if modal.binding.locks.is_locked(SizeField::Ratio) {
                                        modal.binding.toggle_lock(SizeField::Ratio);
                                    }
                                    modal.binding.set_pixels(
                                        p.width.clamp(16, 16_384),
                                        p.height.clamp(16, 16_384),
                                    );
                                }
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new("LoRA 768")
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            );
                            for p in &presets_768 {
                                let selected = p.width == target_w && p.height == target_h;
                                if ui
                                    .selectable_label(
                                        selected,
                                        format!("{} · {}×{}", p.label, p.width, p.height),
                                    )
                                    .clicked()
                                {
                                    if modal.binding.locks.is_locked(SizeField::Ratio) {
                                        modal.binding.toggle_lock(SizeField::Ratio);
                                    }
                                    modal.binding.set_pixels(
                                        p.width.clamp(16, 16_384),
                                        p.height.clamp(16, 16_384),
                                    );
                                }
                            }
                        });
                    semantics.push_node(
                        "combo-canvas-size-preset",
                        "combobox",
                        "Canvas Size Preset",
                        Some(combo.response.rect),
                        true,
                        false,
                        Some(preset_label),
                    );
                });

                let row_w = ui.available_width().max(200.0);
                let label_w = (row_w * 0.36).clamp(96.0, 156.0);
                let gap = 8.0_f32;
                if let Some(a) =
                    anchor_3x3_grid(ui, modal.anchor, label_w, gap, semantics, "canvas-size")
                {
                    modal.anchor = a;
                }
                ui.add_space(4.0);

                let keep_rgb = doc
                    .canvas_background_visible
                    .then_some(doc.canvas_background)
                    .flatten();
                let bg_presets = [
                    ColorPresetOption {
                        label: "Keep Current",
                        swatch_rgb: keep_rgb,
                        is_checkerboard: keep_rgb.is_none(),
                        is_custom: false,
                    },
                    ColorPresetOption {
                        label: "Transparent",
                        swatch_rgb: None,
                        is_checkerboard: true,
                        is_custom: false,
                    },
                    ColorPresetOption {
                        label: "White",
                        swatch_rgb: Some([255, 255, 255]),
                        is_checkerboard: false,
                        is_custom: false,
                    },
                    ColorPresetOption {
                        label: "Black",
                        swatch_rgb: Some([0, 0, 0]),
                        is_checkerboard: false,
                        is_custom: false,
                    },
                    ColorPresetOption {
                        label: "Custom…",
                        swatch_rgb: Some(modal.custom_rgb),
                        is_checkerboard: false,
                        is_custom: true,
                    },
                ];
                let sel_idx = match modal.bg_choice {
                    ResizeBackgroundChoice::KeepCurrent => 0,
                    ResizeBackgroundChoice::Transparent => 1,
                    ResizeBackgroundChoice::White => 2,
                    ResizeBackgroundChoice::Black => 3,
                    ResizeBackgroundChoice::Custom => 4,
                };
                setting_row(ui, "Background", |ui, ctrl_w| {
                    let dd = preset_color_dropdown(
                        ui,
                        "editor_canvas_size_bg",
                        &bg_presets,
                        sel_idx,
                        modal.custom_rgb,
                        ctrl_w,
                    );
                    if let Some(r) = dd.button_rect {
                        semantics.push_node(
                            "combo-canvas-size-bg",
                            "combobox",
                            "Canvas Size Background",
                            Some(r),
                            true,
                            false,
                            Some(bg_presets[sel_idx].label.to_owned()),
                        );
                    }
                    if dd.open_custom_picker {
                        modal.picker_open = true;
                        all_intents.push(EditorUiIntent::OpenColorPicker(
                            ColorPickerTarget::CanvasSizeBackground,
                        ));
                    }
                    if let Some(new_idx) = dd.selected_index {
                        modal.bg_choice = match new_idx {
                            0 => ResizeBackgroundChoice::KeepCurrent,
                            1 => ResizeBackgroundChoice::Transparent,
                            2 => ResizeBackgroundChoice::White,
                            3 => ResizeBackgroundChoice::Black,
                            _ => ResizeBackgroundChoice::Custom,
                        };
                    }
                });
            },
        );

        if let Some(ref o) = out {
            if let Some(dr) = o.dialog_rect {
                semantics.push_node(
                    "dialog-canvas-size",
                    "dialog",
                    "Canvas Size",
                    Some(dr),
                    true,
                    false,
                    None,
                );
            }
            for (act, rect) in &o.button_rects {
                match act {
                    DialogAction::Extra(1) => semantics.push_node(
                        "btn-canvas-size-live-preview",
                        "button",
                        "Live Preview",
                        Some(*rect),
                        true,
                        modal.live_preview,
                        None,
                    ),
                    DialogAction::Ok => semantics.push_node(
                        "btn-canvas-size-apply",
                        "button",
                        "Apply",
                        Some(*rect),
                        can_confirm,
                        false,
                        None,
                    ),
                    DialogAction::Cancel => semantics.push_node(
                        "btn-canvas-size-cancel",
                        "button",
                        "Cancel",
                        Some(*rect),
                        true,
                        false,
                        None,
                    ),
                    _ => {}
                }
            }
        }

        let enter_confirm = out.is_some()
            && !self.color_picker_open
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Enter));

        match out.as_ref().and_then(|o| o.action) {
            Some(DialogAction::Extra(1)) => {
                modal.live_preview = !modal.live_preview;
            }
            Some(DialogAction::Ok) if can_confirm => {
                let (anchor_x, anchor_y) = modal.anchor.factors();
                let [cw_px, ch_px] = modal.binding.pixel_size();
                all_intents.push(EditorUiIntent::Command(EditorCommand::ResizeCanvas {
                    width: cw_px.clamp(16, 16_384),
                    height: ch_px.clamp(16, 16_384),
                    anchor_x,
                    anchor_y,
                    background: modal.resolved_background(doc.canvas_background),
                }));
                self.fit_requested = true;
                modal.open = false;
            }
            Some(DialogAction::Cancel) => {
                modal.open = false;
            }
            _ if !open => {
                modal.open = false;
            }
            _ if enter_confirm && can_confirm => {
                let (anchor_x, anchor_y) = modal.anchor.factors();
                let [cw_px, ch_px] = modal.binding.pixel_size();
                all_intents.push(EditorUiIntent::Command(EditorCommand::ResizeCanvas {
                    width: cw_px.clamp(16, 16_384),
                    height: ch_px.clamp(16, 16_384),
                    anchor_x,
                    anchor_y,
                    background: modal.resolved_background(doc.canvas_background),
                }));
                self.fit_requested = true;
                modal.open = false;
            }
            _ => {}
        }
    }

    fn render_image_size_modal(
        &mut self,
        ctx: &egui::Context,
        state: &EditorState,
        semantics: &mut SemanticCollector,
        all_intents: &mut Vec<EditorUiIntent>,
    ) {
        let Some(doc) = state.active_document() else {
            self.image_size_modal.open = false;
            return;
        };
        let pal = active_palette(ctx);
        let modal = &mut self.image_size_modal;
        let [pw, ph] = modal.binding.pixel_size();
        let target_w = pw.clamp(16, 16_384);
        let target_h = ph.clamp(16, 16_384);
        let can_confirm = !modal.binding.ratio_invalid
            && ((target_w, target_h) != (doc.width, doc.height) || modal.pad_fill);

        let live_preview = modal.live_preview;
        let live_preview_btn = DialogFooterButton::new(
            DialogAction::Extra(1),
            "Live Preview",
            ButtonVariant::Secondary,
        )
        .with_icon(Some(if live_preview {
            Icon::Eye
        } else {
            Icon::EyeOff
        }))
        .with_selected(live_preview);
        let apply_btn = DialogFooterButton::new(DialogAction::Ok, "Apply", ButtonVariant::Primary)
            .with_enabled(can_confirm);
        let cancel_btn =
            DialogFooterButton::new(DialogAction::Cancel, "Cancel", ButtonVariant::Secondary);
        let footer = DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn]);

        let mut open = true;
        let out = modal_dialog_with_footer_opts(
            ctx,
            "Image Size",
            420.0,
            &mut open,
            &footer,
            ModalDialogOptions {
                id_salt: Some("editor_image_size_modal"),
                fixed_height: None,
                auto_fit_height: true,
                transparent_backdrop: true,
            },
            |ui| {
                setting_row(ui, "Current", |ui, _ctrl_w| {
                    ui.label(
                        egui::RichText::new(format!("{} × {} px", doc.width, doc.height))
                            .color(pal.text_secondary),
                    );
                });

                let mut size_nodes: Vec<SizeBindingNode> = Vec::new();
                ui.push_id("editor_image_size_binding", |ui| {
                    width_height_ratio(ui, &mut modal.binding, &mut size_nodes);
                });
                for node in size_nodes {
                    semantics.push_node(
                        format!("editor-image-size-{}", node.id),
                        node.role,
                        node.label,
                        Some(node.rect),
                        node.enabled,
                        node.selected,
                        Some(node.value),
                    );
                }

                ui.add_space(4.0);
                let src_dims = Some([doc.width.max(1), doc.height.max(1)]);
                let mut resize_presets = lora_presets_for(1024, src_dims);
                for p in lora_presets_for(768, src_dims) {
                    if !resize_presets
                        .iter()
                        .any(|q| q.width == p.width && q.height == p.height)
                    {
                        resize_presets.push(p);
                    }
                }
                let preset_text = comp_egui_kit::PAPER_PRESETS
                    .iter()
                    .chain(comp_egui_kit::STANDARD_SIZE_PRESETS.iter())
                    .chain(resize_presets.iter())
                    .find(|p| p.width == target_w && p.height == target_h)
                    .map_or_else(
                        || format!("Custom · {target_w}×{target_h}"),
                        |p| format!("{} · {}", p.label, p.dimensions_text()),
                    );
                setting_row(ui, "Preset", |ui, ctrl_w| {
                    let combo = egui::ComboBox::from_id_salt("editor_image_size_preset")
                        .width(ctrl_w)
                        .truncate()
                        .selected_text(&preset_text)
                        .show_ui(ui, |ui| {
                            ui.label(
                                egui::RichText::new("Paper (300 DPI)")
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            );
                            for preset in &comp_egui_kit::PAPER_PRESETS {
                                let item_text =
                                    format!("{} · {}", preset.label, preset.dimensions_text());
                                let selected =
                                    preset.width == target_w && preset.height == target_h;
                                if ui.selectable_label(selected, item_text).clicked() {
                                    modal.binding.set_pixels(
                                        preset.width.clamp(16, 16_384),
                                        preset.height.clamp(16, 16_384),
                                    );
                                }
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new("Standard")
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            );
                            for preset in &comp_egui_kit::STANDARD_SIZE_PRESETS {
                                let item_text =
                                    format!("{} · {}", preset.label, preset.dimensions_text());
                                let selected =
                                    preset.width == target_w && preset.height == target_h;
                                if ui.selectable_label(selected, item_text).clicked() {
                                    modal.binding.set_pixels(
                                        preset.width.clamp(16, 16_384),
                                        preset.height.clamp(16, 16_384),
                                    );
                                }
                            }
                            ui.separator();
                            ui.label(
                                egui::RichText::new("AI / LoRA")
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            );
                            for preset in &resize_presets {
                                let item_text =
                                    format!("{} · {}", preset.label, preset.dimensions_text());
                                let selected =
                                    preset.width == target_w && preset.height == target_h;
                                if ui.selectable_label(selected, item_text).clicked() {
                                    modal.binding.set_pixels(
                                        preset.width.clamp(16, 16_384),
                                        preset.height.clamp(16, 16_384),
                                    );
                                }
                            }
                        });
                    semantics.push_node(
                        "combo-image-size-preset",
                        "combobox",
                        "Image Size Preset",
                        Some(combo.response.rect),
                        true,
                        false,
                        Some(preset_text),
                    );
                });

                setting_row(ui, "Filter", |ui, ctrl_w| {
                    let cur_label = modal.resample.label();
                    let combo = egui::ComboBox::from_id_salt("editor_image_size_filter")
                        .width(ctrl_w)
                        .truncate()
                        .selected_text(cur_label)
                        .show_ui(ui, |ui| {
                            for &mode in &EditorResample::ALL {
                                if ui
                                    .selectable_label(modal.resample == mode, mode.label())
                                    .clicked()
                                {
                                    modal.resample = mode;
                                }
                            }
                        });
                    semantics.push_node(
                        "combo-image-size-filter",
                        "combobox",
                        "Resample Filter",
                        Some(combo.response.rect),
                        true,
                        false,
                        Some(cur_label.to_owned()),
                    );
                });

                setting_row(ui, "Mode", |ui, ctrl_w| {
                    let mode_opts = [
                        SegmentOption {
                            id: "exact",
                            label: "Exact",
                            icon: None,
                            tooltip: "Resize directly to target W×H",
                        },
                        SegmentOption {
                            id: "pad_fill",
                            label: "Pad Fill",
                            icon: None,
                            tooltip: "Keep aspect ratio inside W×H and fill margins with color",
                        },
                    ];
                    let cur = usize::from(modal.pad_fill);
                    let seg = segmented_control_sized(
                        ui,
                        &mode_opts,
                        cur,
                        ctrl_w,
                        DesignTokens::CONTROL_HEIGHT,
                    );
                    if let Some(sel) = seg.clicked_index {
                        modal.pad_fill = sel == 1;
                    }
                    semantics.push_node(
                        "seg-image-size-mode",
                        "radiogroup",
                        "Image Resize Mode",
                        Some(seg.response.rect),
                        true,
                        false,
                        Some(if modal.pad_fill {
                            "pad_fill".to_owned()
                        } else {
                            "exact".to_owned()
                        }),
                    );
                });

                ui.add_enabled_ui(modal.pad_fill, |ui| {
                    let pad_presets = [
                        ColorPresetOption {
                            label: "Transparent",
                            swatch_rgb: None,
                            is_checkerboard: true,
                            is_custom: false,
                        },
                        ColorPresetOption {
                            label: "White",
                            swatch_rgb: Some([255, 255, 255]),
                            is_checkerboard: false,
                            is_custom: false,
                        },
                        ColorPresetOption {
                            label: "Black",
                            swatch_rgb: Some([0, 0, 0]),
                            is_checkerboard: false,
                            is_custom: false,
                        },
                        ColorPresetOption {
                            label: "Custom…",
                            swatch_rgb: Some(modal.custom_rgb),
                            is_checkerboard: false,
                            is_custom: true,
                        },
                    ];
                    let sel_idx = match modal.pad_choice {
                        ResizeBackgroundChoice::Transparent
                        | ResizeBackgroundChoice::KeepCurrent => 0,
                        ResizeBackgroundChoice::White => 1,
                        ResizeBackgroundChoice::Black => 2,
                        ResizeBackgroundChoice::Custom => 3,
                    };
                    setting_row(ui, "Background", |ui, ctrl_w| {
                        let dd = preset_color_dropdown(
                            ui,
                            "editor_image_size_pad_bg",
                            &pad_presets,
                            sel_idx,
                            modal.custom_rgb,
                            ctrl_w,
                        );
                        if let Some(r) = dd.button_rect {
                            semantics.push_node(
                                "combo-image-size-bg",
                                "combobox",
                                "Pad Fill Background",
                                Some(r),
                                modal.pad_fill,
                                false,
                                Some(pad_presets[sel_idx].label.to_owned()),
                            );
                        }
                        if dd.open_custom_picker {
                            modal.picker_open = true;
                            all_intents.push(EditorUiIntent::OpenColorPicker(
                                ColorPickerTarget::ImageSizePadBackground,
                            ));
                        }
                        if let Some(new_idx) = dd.selected_index {
                            modal.pad_choice = match new_idx {
                                0 => ResizeBackgroundChoice::Transparent,
                                1 => ResizeBackgroundChoice::White,
                                2 => ResizeBackgroundChoice::Black,
                                _ => ResizeBackgroundChoice::Custom,
                            };
                        }
                    });
                });
            },
        );

        if let Some(ref o) = out {
            if let Some(dr) = o.dialog_rect {
                semantics.push_node(
                    "dialog-image-size",
                    "dialog",
                    "Image Size",
                    Some(dr),
                    true,
                    false,
                    None,
                );
            }
            for (act, rect) in &o.button_rects {
                match act {
                    DialogAction::Extra(1) => semantics.push_node(
                        "btn-image-size-live-preview",
                        "button",
                        "Live Preview",
                        Some(*rect),
                        true,
                        modal.live_preview,
                        None,
                    ),
                    DialogAction::Ok => semantics.push_node(
                        "btn-image-size-apply",
                        "button",
                        "Apply",
                        Some(*rect),
                        can_confirm,
                        false,
                        None,
                    ),
                    DialogAction::Cancel => semantics.push_node(
                        "btn-image-size-cancel",
                        "button",
                        "Cancel",
                        Some(*rect),
                        true,
                        false,
                        None,
                    ),
                    _ => {}
                }
            }
        }

        let enter_confirm = out.is_some()
            && !self.color_picker_open
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Enter));

        match out.as_ref().and_then(|o| o.action) {
            Some(DialogAction::Extra(1)) => {
                modal.live_preview = !modal.live_preview;
            }
            Some(DialogAction::Ok) if can_confirm => {
                let [iw_px, ih_px] = modal.binding.pixel_size();
                all_intents.push(EditorUiIntent::Command(EditorCommand::ResizeImage {
                    width: iw_px.clamp(16, 16_384),
                    height: ih_px.clamp(16, 16_384),
                    resample: modal.resample,
                    pad_rgba: modal.effective_pad_rgba(),
                }));
                self.fit_requested = true;
                modal.open = false;
            }
            Some(DialogAction::Cancel) => {
                modal.open = false;
            }
            _ if !open => {
                modal.open = false;
            }
            _ if enter_confirm && can_confirm => {
                let [iw_px, ih_px] = modal.binding.pixel_size();
                all_intents.push(EditorUiIntent::Command(EditorCommand::ResizeImage {
                    width: iw_px.clamp(16, 16_384),
                    height: ih_px.clamp(16, 16_384),
                    resample: modal.resample,
                    pad_rgba: modal.effective_pad_rgba(),
                }));
                self.fit_requested = true;
                modal.open = false;
            }
            _ => {}
        }
    }

    fn probe_clipboard_for_new_doc(&mut self) {
        self.new_doc_clipboard_dims = None;
        self.new_doc_clipboard_label = None;
        match clipboard_import::probe_clipboard_source(&mut self.clipboard, &self.clipboard_slot) {
            Some(clipboard_import::ClipboardProbe::Ready(img)) => {
                if set_shared_clipboard_rgba8(
                    &self.clipboard_slot,
                    img.width,
                    img.height,
                    img.rgba8,
                ) {
                    self.new_doc_clipboard_dims = Some((img.width, img.height));
                    self.new_doc_clipboard_label = Some(img.source_label);
                }
            }
            Some(clipboard_import::ClipboardProbe::RemoteUrl(url)) => {
                self.new_doc_source_input = url;
                self.new_doc_clipboard_label = Some("Clipboard URL".to_owned());
            }
            Some(clipboard_import::ClipboardProbe::InternalSlot { width, height }) => {
                self.new_doc_clipboard_dims = Some((width, height));
                self.new_doc_clipboard_label = Some("Clipboard".to_owned());
            }
            None => {}
        }
    }

    fn paste_from_slot_into_doc_or_new(
        &mut self,
        state: &EditorState,
        layer_name: String,
        w: u32,
        h: u32,
        source_label: Option<String>,
        at_doc_pos: Option<[i32; 2]>,
    ) {
        if let Some(doc) = state.active_document() {
            let doc_id = doc.id;
            let (ox, oy, center) = if let Some([cx, cy]) = at_doc_pos {
                (cx - (w as i32) / 2, cy - (h as i32) / 2, false)
            } else if let Some(sel) = doc.selection {
                let cx = (sel.bounds_px[0] + sel.bounds_px[2]) / 2;
                let cy = (sel.bounds_px[1] + sel.bounds_px[3]) / 2;
                (cx - (w as i32) / 2, cy - (h as i32) / 2, false)
            } else {
                (0, 0, true)
            };
            self.pending_paste_meta = Some(PendingPasteMeta {
                doc_id,
                prev_doc_revision: doc.doc_revision,
                prev_active_layer_id: doc.active_layer_id,
                layer_name: layer_name.clone(),
                width: w,
                height: h,
                cursor_offset: at_doc_pos,
                source_label,
            });
            self.dispatch_cmd(EditorCommand::PasteClipboardLayer {
                name: Some(layer_name),
                offset_x: ox,
                offset_y: oy,
                center_in_canvas: center,
            });
        } else {
            self.pending_paste_after_new_doc = Some((layer_name, w, h, source_label));
            self.dispatch_cmd(EditorCommand::NewDocument {
                title: Some("Clipboard".to_owned()),
                width: w.clamp(16, 16_384),
                height: h.clamp(16, 16_384),
            });
            self.fit_requested = true;
        }
    }

    fn drain_debug_commands(&mut self, ctx: &egui::Context) {
        while let Ok(cmd) = self.debug_rx.try_recv() {
            match cmd {
                GuiDebugCommand::CaptureScreenshot { request, reply } => {
                    let now = Instant::now();
                    let deadline =
                        now + Duration::from_millis(request.timeout_ms.clamp(250, 30_000));
                    self.pending_screenshots.push_back(PendingScreenshot {
                        request,
                        enqueued_at: now,
                        deadline,
                        reply,
                    });
                    ctx.request_repaint();
                }
                GuiDebugCommand::CaptureUiTree { reply } => {
                    self.pending_ui_trees.push(reply);
                    ctx.request_repaint();
                }
                GuiDebugCommand::PerformAction { request, reply } => {
                    self.pending_actions.push((request, reply));
                    ctx.request_repaint();
                }
                GuiDebugCommand::ResizeWindow { request, reply } => {
                    let min_w = f32::from(self.config.workspace.min_width_pt.max(640));
                    let min_h = f32::from(self.config.workspace.min_height_pt.max(420));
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
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                    }
                }
                GuiDebugCommand::WindowControl { request, reply } => {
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
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                    }
                }
            }
        }
    }

    fn process_pending_debug(&mut self, ctx: &egui::Context, state: &EditorState) {
        let rev = state.revision;
        let content_gen = state.active_document().map(|d| d.doc_revision).unwrap_or(0);

        if !self.pending_ui_trees.is_empty() {
            let nodes: Vec<SemanticNode> = self
                .last_nodes
                .iter()
                .map(|n| SemanticNode {
                    id: n.id.clone(),
                    role: n.role.clone(),
                    label: n.label.clone(),
                    bounds: n.rect.map(|r| RectBounds {
                        x: r.left(),
                        y: r.top(),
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
                window_id: "main".to_owned(),
                captured_at_ms: now_ms(),
                frame_id: self.frame_id,
                rendered_revision: rev,
                rendered_generation: content_gen,
                window_size: [
                    u32::from(self.last_window_width),
                    u32::from(self.last_window_height),
                ],
                pixels_per_point: self.last_ppp,
                scope_note: "egui semantic overlay tree".to_owned(),
                nodes,
            };
            for tx in self.pending_ui_trees.drain(..) {
                let _ = tx.send(Ok(report.clone()));
            }
        }

        for (req, tx) in self.pending_actions.drain(..) {
            if req.target_id == "window-root" || req.target_id == "main" {
                let min_w = f32::from(self.config.workspace.min_width_pt.max(640));
                let min_h = f32::from(self.config.workspace.min_height_pt.max(420));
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
                            let _ = tx.send(Err(ProtocolError::new(code, message)));
                        } else {
                            self.pending_window_cmd =
                                Some(PendingWindowReply::Action { reply: tx });
                            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                            ctx.request_repaint();
                        }
                    }
                    None => {
                        let _ = tx.send(Err(ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!("unsupported window action: {}", req.action),
                        )));
                    }
                }
                continue;
            }

            if req.target_id == "editor-canvas-stage" {
                let mut handled = true;
                if let Some(rest) = req.action.strip_prefix("pan:") {
                    let mut parts = rest.split(',');
                    if let (Some(Ok(dx)), Some(Ok(dy))) = (
                        parts.next().map(str::trim).map(str::parse::<f32>),
                        parts.next().map(str::trim).map(str::parse::<f32>),
                    ) {
                        self.pan += Vec2::new(dx, dy);
                    } else {
                        handled = false;
                    }
                } else if let Some(rest) = req.action.strip_prefix("zoom_by:") {
                    if let Ok(factor) = rest.trim().parse::<f32>()
                        && factor.is_finite()
                        && factor > 0.0
                    {
                        self.zoom = (self.zoom * factor).clamp(0.05, 64.0);
                    } else {
                        handled = false;
                    }
                } else if let Some(rest) = req.action.strip_prefix("zoom_set:") {
                    if let Ok(z) = rest.trim().parse::<f32>()
                        && z.is_finite()
                        && z > 0.0
                    {
                        self.zoom = z.clamp(0.05, 64.0);
                    } else {
                        handled = false;
                    }
                } else if let Some(rest) = req.action.strip_prefix("wheel_zoom:") {
                    if let Ok(raw_y) = rest.trim().parse::<f32>()
                        && raw_y.is_finite()
                    {
                        if let Some(factor) = compute_scroll_zoom_factor(raw_y, 1.0) {
                            self.zoom = (self.zoom * factor).clamp(0.05, 64.0);
                        }
                    } else {
                        handled = false;
                    }
                } else if req.action == "zoom_fit" {
                    self.fit_requested = true;
                } else if req.action == "zoom_100" {
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                } else if req.action == "ctrl_v" {
                    self.injected_events.push(egui::Event::Paste(String::new()));
                } else if req.action == "click" || req.action == "double_click" {
                    if let Some(rect) = self
                        .last_nodes
                        .iter()
                        .find(|n| n.id == req.target_id)
                        .and_then(|n| n.rect)
                    {
                        let pos = rect.center();
                        let clicks = if req.action == "double_click" { 2 } else { 1 };
                        self.injected_events.push(egui::Event::PointerMoved(pos));
                        for _ in 0..clicks {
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
                    } else {
                        handled = false;
                    }
                } else {
                    handled = false;
                }

                if handled {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint();
                    let _ = tx.send(Ok(true));
                } else {
                    let _ = tx.send(Err(ProtocolError::new(
                        ERR_INVALID_REQUEST,
                        format!("unsupported canvas action: {}", req.action),
                    )));
                }
                continue;
            }

            let Some(node) = self.last_nodes.iter().find(|n| n.id == req.target_id) else {
                let _ = tx.send(Err(ProtocolError::new(
                    ERR_TARGET_UNAVAILABLE,
                    format!("semantic node '{}' not found", req.target_id),
                )));
                continue;
            };
            if !node.enabled {
                let _ = tx.send(Ok(false));
                continue;
            }
            let Some(rect) = node.rect else {
                let _ = tx.send(Err(ProtocolError::new(
                    ERR_TARGET_UNAVAILABLE,
                    format!("semantic node '{}' has no bounds", req.target_id),
                )));
                continue;
            };
            let pos = rect.center();
            match req.action.as_str() {
                "click" | "double_click" => {
                    let clicks = if req.action == "double_click" { 2 } else { 1 };
                    self.injected_events.push(egui::Event::PointerMoved(pos));
                    for _ in 0..clicks {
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
                    let _ = tx.send(Ok(true));
                }
                other => {
                    let _ = tx.send(Err(ProtocolError::new(
                        ERR_INVALID_REQUEST,
                        format!("unsupported GUI action: {other}"),
                    )));
                }
            }
        }

        for ev in self.plugin_bridge.drain_events() {
            match ev {
                fw_shell::plugin::PluginActionEvent::Progress { progress, .. } => {
                    self.status_is_error = false;
                    self.status_notice = Some(if progress.message.is_empty() {
                        format!("{} ({:.0}%)", progress.stage, progress.percent)
                    } else {
                        progress.message
                    });
                }
                fw_shell::plugin::PluginActionEvent::Finished { outcome, .. } => match outcome {
                    fw_shell::plugin::PluginActionOutcome::ActionResult(res) => {
                        self.status_is_error = false;
                        if let Some(notice) = res.notice {
                            self.status_notice = Some(notice.message);
                        }
                        for path in res.import_layer_paths {
                            self.dispatch_cmd(EditorCommand::ImportLayer {
                                path: path.to_string_lossy().into_owned(),
                            });
                        }
                    }
                    fw_shell::plugin::PluginActionOutcome::Failed { message, .. } => {
                        self.status_is_error = true;
                        self.status_notice = Some(format!("Plugin error: {message}"));
                    }
                    fw_shell::plugin::PluginActionOutcome::Cancelled => {
                        self.status_is_error = false;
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
                        window_id: "main".to_owned(),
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
        while let Some(front) = self.pending_screenshots.front() {
            if now >= front.deadline {
                let expired = self.pending_screenshots.pop_front().unwrap();
                let _ = expired.reply.send(Err(ProtocolError::new(
                    ERR_BARRIER_UNMET,
                    "screenshot barrier timed out",
                )));
                continue;
            }
            let min_rev_ok = front.request.min_revision.is_none_or(|r| rev >= r);
            let min_gen_ok = front
                .request
                .min_generation
                .is_none_or(|g| content_gen >= g);
            if !min_rev_ok || !min_gen_ok {
                ctx.request_repaint_after(Duration::from_millis(16));
                break;
            }
            let req = self.pending_screenshots.pop_front().unwrap();
            let screenshot_dir = self.paths.screenshot_dir.clone();
            let frame_id = self.frame_id;
            request_viewport_screenshot(ctx, move |raw| {
                match encode_png_rgba8(raw.width, raw.height, &raw.rgba8) {
                    Ok(png_bytes) if png_bytes.len() <= MAX_SCREENSHOT_ARTIFACT_BYTES => {
                        let out_path = screenshot_dir.join(format!(
                            "shot-{}-{}.png",
                            req.request.request_id,
                            now_ms()
                        ));
                        match write_bytes_atomically(&png_bytes, &out_path) {
                            Ok(()) => {
                                let _ = req.reply.send(Ok(ScreenshotArtifact {
                                    request_id: req.request.request_id,
                                    window_id: "main".to_owned(),
                                    captured_at_ms: now_ms(),
                                    width: raw.width,
                                    height: raw.height,
                                    encoding: "png".to_owned(),
                                    artifact_path: out_path.to_string_lossy().into_owned(),
                                    byte_len: png_bytes.len() as u64,
                                    frame_id,
                                    rendered_revision: Some(rev),
                                    rendered_generation: Some(content_gen),
                                    capture_latency_ms: req.enqueued_at.elapsed().as_secs_f64()
                                        * 1000.0,
                                    scope_note: "eframe/glow framebuffer screenshot".to_owned(),
                                }));
                            }
                            Err(e) => {
                                let _ = req.reply.send(Err(ProtocolError::new(
                                    ERR_INVALID_REQUEST,
                                    format!("failed to write screenshot artifact: {e}"),
                                )));
                            }
                        }
                    }
                    Ok(_) => {
                        let _ = req.reply.send(Err(ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            "screenshot artifact exceeds 32 MiB cap",
                        )));
                    }
                    Err(e) => {
                        let _ = req.reply.send(Err(ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!("failed to encode screenshot PNG: {e}"),
                        )));
                    }
                }
            });
            break;
        }
    }
}

impl eframe::App for EditorEguiApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.extreme_bg_color.to_normalized_gamma_f32()
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !self.injected_events.is_empty() {
            raw_input.events.append(&mut self.injected_events);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.service_focus_request(ctx, frame);
        self.drain_debug_commands(ctx);
        if self.pending_window_cmd.is_some()
            || !self.pending_screenshots.is_empty()
            || !self.pending_ui_trees.is_empty()
            || !self.pending_actions.is_empty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_id += 1;

        if *self.quit_rx.borrow() && !self.close_sent {
            self.close_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.service_focus_request(&ctx, frame);

        let is_maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        self.last_window_maximized = is_maximized;
        if !is_maximized {
            let win_rect = ctx.content_rect();
            if win_rect.width() > 200.0 && win_rect.height() > 200.0 {
                self.last_window_width = win_rect.width().round() as u16;
                self.last_window_height = win_rect.height().round() as u16;
            }
        }

        let scale = self.current_scale_state(&ctx);
        self.theme_ctl.sync(
            &ctx,
            self.prefs.theme_mode,
            scale.effective_font_scale,
            &self.active_font.egui_family,
        );
        self.drain_debug_commands(&ctx);

        let state = self.state_rx.borrow().clone();

        // Intercept OS window close button if there are unsaved documents
        if !self.close_sent && ctx.input(|i| i.viewport().close_requested()) {
            if state.documents.iter().any(|d| d.dirty) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.unsaved_confirm_modal.is_none() {
                    self.begin_close_action(&ctx, &state, PendingCloseAction::QuitApp);
                }
            } else {
                self.close_sent = true;
            }
        }

        // Continue pending close/quit automatically after a requested Save finishes cleanly
        if let Some((saved_doc_id, next_action)) = self.pending_close_after_save.clone() {
            let doc_clean = state
                .documents
                .iter()
                .find(|d| d.id == saved_doc_id)
                .is_none_or(|d| !d.dirty);
            if doc_clean {
                self.pending_close_after_save = None;
                self.begin_close_action(&ctx, &state, next_action);
            } else if !self.save_file_dialog.is_open()
                && self.pending_io_path.is_none()
                && self.flatten_confirm_modal.is_none()
            {
                // User cancelled the Save As dialog or save failed -> abort pending close
                self.pending_close_after_save = None;
            }
        }
        if state.revision != self.last_seen_state_rev {
            self.last_seen_state_rev = state.revision;
            if let Some(kind) = self.pending_object_selection.take()
                && let Some(doc) = state.active_document()
            {
                match kind {
                    ObjectCommitSelection::VectorItem => {
                        if let Some(layer) = doc.active_layer_id
                            && let Some(summary) = doc.layers.iter().find(|l| l.id == layer)
                            && summary.kind == editor_protocol::LayerKind::Vector
                        {
                            let ids: Vec<editor_protocol::VectorItemId> = self
                                .doc_store
                                .read()
                                .ok()
                                .map(|g| {
                                    g.get(doc.id)
                                        .and_then(|d| d.layers.iter().find(|l| l.meta.id == layer))
                                        .and_then(|l| l.vector_data())
                                        .map(|v| v.items.iter().map(|it| it.id).collect())
                                        .unwrap_or_default()
                                })
                                .unwrap_or_default();
                            if let Some(&id) = ids.last() {
                                set_selected_vector_items(
                                    &mut self.vector_canvas,
                                    doc.id,
                                    layer,
                                    vec![id],
                                );
                            }
                        }
                    }
                    ObjectCommitSelection::LayerObject => {
                        if let Some(layer) = doc.active_layer_id {
                            set_selected_layer_objects(
                                &mut self.vector_canvas,
                                doc.id,
                                vec![layer],
                            );
                        }
                    }
                    ObjectCommitSelection::Clear => {
                        clear_vector_selection(&mut self.vector_canvas);
                    }
                }
            }
            if let Some(err) = &state.last_error {
                if err.code == "flatten_confirmation_required" {
                    let pending = self.pending_io_path.take();
                    if let Some((path, is_export, quality)) = pending {
                        self.flatten_confirm_modal = Some(PendingFlattenModal {
                            path,
                            message: err.message.clone(),
                            is_export,
                            quality,
                        });
                    } else if let Some(save_path) =
                        state.active_document().and_then(|d| d.save_path.clone())
                    {
                        self.flatten_confirm_modal = Some(PendingFlattenModal {
                            path: save_path,
                            message: err.message.clone(),
                            is_export: false,
                            quality: None,
                        });
                    }
                } else {
                    self.pending_io_path = None;
                }
                self.status_notice = Some(format!("{}: {}", err.code, err.message));
                self.status_is_error = true;
            } else if let Some((path, is_export, _)) = self.pending_io_path.take() {
                let fname = Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&path);
                self.status_notice = Some(if is_export {
                    format!("Exported {fname}")
                } else {
                    format!("Saved {fname}")
                });
                self.status_is_error = false;
            } else if self.status_is_error {
                self.status_notice = None;
                self.status_is_error = false;
            }
        }

        // Poll async remote URL image fetch (non-blocking paste / New Document from URL)
        if let Some((target, rx)) = self.pending_url_fetch.take() {
            match rx.try_recv() {
                Ok(Ok(img)) => {
                    if set_shared_clipboard_rgba8(
                        &self.clipboard_slot,
                        img.width,
                        img.height,
                        img.rgba8,
                    ) {
                        match target {
                            PendingUrlFetchTarget::PasteIntoActiveDoc { at_doc_pos } => {
                                self.paste_from_slot_into_doc_or_new(
                                    &state,
                                    img.label,
                                    img.width,
                                    img.height,
                                    Some(img.source_label),
                                    at_doc_pos,
                                );
                                self.status_is_error = false;
                                self.status_notice = Some("Pasted image from URL".to_owned());
                            }
                            PendingUrlFetchTarget::NewDocFromImage {
                                title,
                                width,
                                height,
                                background,
                            } => {
                                let w = width.unwrap_or(img.width).clamp(16, 16_384);
                                let h = height.unwrap_or(img.height).clamp(16, 16_384);
                                self.pending_new_doc_bg = background;
                                self.pending_paste_after_new_doc = Some((
                                    img.label,
                                    img.width,
                                    img.height,
                                    Some(img.source_label),
                                ));
                                self.dispatch_cmd(EditorCommand::NewDocument {
                                    title: title.or_else(|| Some("URL Image".to_owned())),
                                    width: w,
                                    height: h,
                                });
                                self.fit_requested = true;
                                self.status_is_error = false;
                                self.status_notice = Some("Created document from URL".to_owned());
                            }
                            PendingUrlFetchTarget::ProbeNewDocModal => {
                                self.new_doc_clipboard_dims = Some((img.width, img.height));
                                self.new_doc_clipboard_label = Some(img.source_label);
                                self.new_doc_width = img.width.clamp(16, 16_384);
                                self.new_doc_height = img.height.clamp(16, 16_384);
                                self.new_doc_paste_clipboard = true;
                                self.status_is_error = false;
                                self.status_notice = Some(format!(
                                    "Loaded URL image ({} × {} px)",
                                    img.width, img.height
                                ));
                            }
                        }
                    }
                }
                Ok(Err(err)) => {
                    self.status_is_error = true;
                    self.status_notice = Some(err);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.pending_url_fetch = Some((target, rx));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status_is_error = true;
                    self.status_notice = Some("URL image fetch cancelled".to_owned());
                }
            }
        }

        if let Some(bg_rgb) = self.pending_new_doc_bg.take() {
            if state.active_doc_id.is_some() {
                self.dispatch_cmd(EditorCommand::SetCanvasBackground {
                    color: Some(bg_rgb),
                    visible: true,
                });
            } else {
                self.pending_new_doc_bg = Some(bg_rgb);
            }
        }

        if let Some((layer_name, w, h, source_label)) = self.pending_paste_after_new_doc.take() {
            if let Some(doc) = state.active_document() {
                self.pending_paste_meta = Some(PendingPasteMeta {
                    doc_id: doc.id,
                    prev_doc_revision: doc.doc_revision,
                    prev_active_layer_id: doc.active_layer_id,
                    layer_name: layer_name.clone(),
                    width: w,
                    height: h,
                    cursor_offset: None,
                    source_label,
                });
                self.dispatch_cmd(EditorCommand::PasteClipboardLayer {
                    name: Some(layer_name),
                    offset_x: 0,
                    offset_y: 0,
                    center_in_canvas: true,
                });
            } else {
                self.pending_paste_after_new_doc = Some((layer_name, w, h, source_label));
            }
        }
        if let Some(meta) = self.pending_paste_meta.take() {
            if let Some(doc) = state.active_document()
                && doc.id == meta.doc_id
                && doc.doc_revision > meta.prev_doc_revision
                && let Some(layer_id) = doc.active_layer_id
                && Some(layer_id) != meta.prev_active_layer_id
                && doc
                    .layers
                    .iter()
                    .any(|l| l.id == layer_id && l.pixel_tile_count > 0)
            {
                self.paste_options = Some(PasteOptionsState {
                    doc_id: meta.doc_id,
                    layer_id,
                    layer_name: meta.layer_name,
                    width: meta.width,
                    height: meta.height,
                    paste_cursor_offset: meta.cursor_offset,
                    source_label: meta.source_label,
                });
                self.prefs.focus_panel("history");
            } else {
                self.pending_paste_meta = Some(meta);
            }
        }

        // Sync Crop Tool lifecycle with active tool and document dimensions (without touching doc.selection)
        if state.active_tool == EditorTool::Crop {
            if let Some(doc) = state.active_document() {
                let dims_key = CropToolState::dims_key(doc.width, doc.height);
                if self.crop_tool.initialized_doc != Some((doc.id, dims_key)) {
                    self.crop_tool.init_for_document(doc);
                }
            } else {
                self.crop_tool.initialized_doc = None;
                self.crop_tool.rect = None;
                self.crop_tool.drag = None;
            }
        } else {
            self.crop_tool.initialized_doc = None;
            self.crop_tool.post_crop_full = false;
            self.crop_tool.rect = None;
            self.crop_tool.drag = None;
        }

        self.handle_shortcuts(&ctx, frame, &state);

        // Prune thumbnail textures & compositor cache for closed documents
        let open_doc_ids: HashSet<_> = state.documents.iter().map(|d| d.id).collect();
        self.layer_thumbs
            .retain(|(doc_id, _), _| open_doc_ids.contains(doc_id));
        self.canvas_pipeline.evict_closed_documents(&open_doc_ids);

        if let Some(paths) = self.open_file_dialog.poll() {
            for p in paths {
                self.dispatch_cmd(EditorCommand::OpenFile {
                    path: p.to_string_lossy().into_owned(),
                });
                self.fit_requested = true;
            }
        }
        if let Some(paths) = self.import_layer_dialog.poll() {
            for p in paths {
                self.dispatch_cmd(EditorCommand::ImportLayer {
                    path: p.to_string_lossy().into_owned(),
                });
            }
        }
        if let Some(Some(path)) = self.save_file_dialog.poll() {
            let p_str = path.to_string_lossy().into_owned();
            self.pending_io_path = Some((p_str.clone(), false, None));
            self.status_is_error = false;
            self.status_notice = Some("Saving document…".to_owned());
            self.dispatch_cmd(EditorCommand::SaveDocument { path: Some(p_str) });
        }
        if let Some(Some(path)) = self.export_file_dialog.poll() {
            let p_str = path.to_string_lossy().into_owned();
            self.pending_io_path = Some((p_str.clone(), true, None));
            self.status_is_error = false;
            self.status_notice = Some("Exporting image…".to_owned());
            self.dispatch_cmd(EditorCommand::ExportDocument {
                path: p_str,
                confirm_flatten: false,
                quality: None,
            });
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
        if let Some(Some(plugin_dir)) = self.install_plugin_dialog.poll() {
            let _ = apply_picked_plugin_install(&ctx, &plugin_dir);
        }

        let drop_poll = poll_file_drop(&ctx);
        if !drop_poll.dropped_paths.is_empty() {
            let import_mode = state.active_doc_id.is_some() && ctx.input(|i| i.modifiers.shift);
            for p in drop_poll.dropped_paths {
                let path_str = p.to_string_lossy().into_owned();
                if import_mode {
                    self.dispatch_cmd(EditorCommand::ImportLayer { path: path_str });
                } else {
                    self.dispatch_cmd(EditorCommand::OpenFile { path: path_str });
                    self.fit_requested = true;
                }
            }
        }

        let mut semantics = SemanticCollector::default();
        let mut all_intents = Vec::new();
        let mut prefs_changed = false;

        let pal = comp_egui_kit::active_palette(&ctx);
        let plugin_menu_panels: Vec<PluginMenuPanelRef> = self
            .plugin_bridge
            .ensure_discovered(false)
            .panels
            .iter()
            .map(|p| PluginMenuPanelRef {
                unique_id: p.unique_id.clone(),
                title: p.spec.title.clone(),
            })
            .collect();
        egui::Panel::top("editor_top_bar")
            .frame(egui::Frame::NONE.fill(pal.bg_surface))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let (intents, changed) = render_top_bar(
                    &ctx,
                    ui,
                    &state,
                    &mut self.prefs,
                    &self.config.quick_actions,
                    self.is_fullscreen,
                    &mut self.active_menu,
                    &mut self.menu_anchors,
                    &mut self.overflow_open,
                    &mut self.overflow_anchor,
                    &mut self.appearance_anchor,
                    &plugin_menu_panels,
                    &mut semantics,
                );
                all_intents.extend(intents);
                if changed {
                    prefs_changed = true;
                }
                let tab_intents =
                    render_doc_tabs(ui, &state, &mut self.doc_tabs_menu, &mut semantics);
                all_intents.extend(tab_intents);
            });

        egui::Panel::bottom("editor_status_bar")
            .frame(egui::Frame::NONE.fill(pal.bg_surface))
            .show_separator_line(true)
            .show(ui, |ui| {
                let st_intents = render_status_bar(
                    ui,
                    &state,
                    self.zoom,
                    self.cursor_doc_px,
                    self.status_notice.as_deref(),
                    self.status_is_error,
                    &mut semantics,
                );
                all_intents.extend(st_intents);
            });

        egui::Panel::left("editor_tool_rail")
            .frame(egui::Frame::NONE.fill(pal.bg_surface))
            .resizable(false)
            .exact_size(components::tool_rail::rail_panel_width(
                self.prefs.tool_rail_two_columns,
            ))
            .show(ui, |ui| {
                let rail_intents = render_tool_rail(
                    &ctx,
                    ui,
                    &state,
                    &mut self.prefs.tool_rail_two_columns,
                    &mut self.shape_opts,
                    self.transform_session.as_ref().map(|s| s.mode),
                    &mut self.last_transform_mode,
                    &mut self.last_tool_per_group,
                    &mut self.open_flyout_group,
                    &mut self.flyout_anchor,
                    &mut semantics,
                );
                all_intents.extend(rail_intents);
            });

        let (docked_right_w, right_intents) = {
            let mut layers_ui = LayersPanelUiState {
                doc_store: &self.doc_store,
                thumbs: &mut self.layer_thumbs,
                mask_thumbs: &mut self.mask_thumbs,
                drag_reorder_layer: &mut self.layer_drag_reorder,
                drag_mask_layer: &mut self.drag_mask_layer,
                drag_reorder_item: &mut self.layer_item_drag_reorder,
                expanded_vector_layers: &mut self.expanded_vector_layers,
                rename_vector_item: &mut self.rename_vector_item,
                opacity_gesture_id: &mut self.opacity_gesture_id,
                next_gesture_seq: &mut self.next_gesture_seq,
            };
            render_right_panels(
                ui,
                &state,
                &mut self.prefs,
                &mut layers_ui,
                &mut self.paste_options,
                &mut self.selection_opts,
                &mut self.paint_opts,
                &mut self.fill_opts,
                &mut self.gradient_opts,
                &self.gradient_draft,
                &mut self.liquify_opts,
                &mut self.crop_tool,
                &mut self.shape_opts,
                &self.pen_draft,
                &mut self.text_opts,
                &mut self.align_opts,
                &mut self.object_opts,
                &mut self.transform_session,
                &mut self.vector_canvas,
                &mut self.plugin_bridge,
                &mut self.dock_tab_menu,
                &mut self.dock_add_menu,
                f32::from(self.config.workspace.right_sidebar_width),
                0.0,
                0.0,
                self.zoom,
                &mut semantics,
            )
        };
        if let Some(w) = docked_right_w {
            self.config.workspace.right_sidebar_width = (w.round() as u16).clamp(220, 560);
        }
        all_intents.extend(right_intents);

        if let Some((mv_doc, mv_layer, _)) = self.mask_view {
            let valid = state.active_document().is_some_and(|d| {
                d.id == mv_doc && d.layers.iter().any(|l| l.id == mv_layer && l.has_mask)
            });
            if !valid {
                self.mask_view = None;
            }
        }

        let new_layer_popover_open = ctx.data(|d| {
            d.get_temp::<bool>(egui::Id::unique("editor_layers_new_layer_popover"))
                .unwrap_or(false)
        });
        let has_canvas_modal = self.has_modal_open()
            || self.quick_color.open
            || self.quick_color.picking_from_canvas
            || self.canvas_ctx_open
            || self.layer_ctx_open
            || self.active_menu.is_some()
            || new_layer_popover_open;

        let active_resize_preview = if let Some(doc) = state.active_document() {
            if self.canvas_size_modal.open && self.canvas_size_modal.live_preview {
                let [pw, ph] = self.canvas_size_modal.binding.pixel_size();
                let target_w = pw.clamp(16, 16_384);
                let target_h = ph.clamp(16, 16_384);
                let (bg, bg_vis) = match self
                    .canvas_size_modal
                    .resolved_background(doc.canvas_background)
                {
                    None => (doc.canvas_background, doc.canvas_background_visible),
                    Some(c) => (c, true),
                };
                Some(CanvasResizePreview::CanvasSize {
                    doc_id: doc.id,
                    new_width: target_w,
                    new_height: target_h,
                    anchor: self.canvas_size_modal.anchor,
                    background: bg,
                    background_visible: bg_vis,
                })
            } else if self.image_size_modal.open && self.image_size_modal.live_preview {
                let [pw, ph] = self.image_size_modal.binding.pixel_size();
                let target_w = pw.clamp(16, 16_384);
                let target_h = ph.clamp(16, 16_384);
                Some(CanvasResizePreview::ImageSize {
                    doc_id: doc.id,
                    doc_revision: doc.doc_revision,
                    new_width: target_w,
                    new_height: target_h,
                    resample: self.image_size_modal.resample,
                    pad_rgba: self.image_size_modal.effective_pad_rgba(),
                })
            } else {
                None
            }
        } else {
            None
        };

        if let Some(doc) = state.active_document() {
            self.filter_preview_cache.ensure_preview(
                &ctx,
                &self.doc_store,
                doc.id,
                doc.doc_revision,
                self.adjustment_modal.as_ref(),
                self.filter_modal.as_ref(),
            );
        } else {
            self.filter_preview_cache.clear();
        }
        let active_filter_preview_tex = self.filter_preview_cache.texture();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let stage_out = render_canvas_stage(
                    ui,
                    &state,
                    &self.config,
                    &self.doc_store,
                    &self.diag_slot,
                    &mut self.canvas_pipeline,
                    &mut self.zoom,
                    &mut self.pan,
                    &mut self.fit_requested,
                    &mut self.move_drag,
                    &mut self.guide_drag,
                    &mut self.selection_drag,
                    self.selection_opts,
                    &mut self.paint_opts,
                    &mut self.brush_canvas,
                    &self.fill_opts,
                    &self.gradient_opts,
                    &mut self.gradient_draft,
                    self.liquify_opts,
                    &mut self.liquify_drag,
                    &mut self.crop_tool,
                    &self.shape_opts,
                    &mut self.pen_draft,
                    &self.text_opts,
                    &mut self.transform_session,
                    &mut self.vector_canvas,
                    self.mask_view.map(|(_, lid, mode)| (lid, mode)),
                    active_resize_preview.as_ref(),
                    active_filter_preview_tex,
                    has_canvas_modal,
                    &mut self.next_gesture_seq,
                    &mut semantics,
                );
                self.cursor_doc_px = stage_out.cursor_doc_px;
                if self.quick_color.picking_from_canvas {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                    if ctx.input(|i| i.key_pressed(Key::Escape)) {
                        self.quick_color.picking_from_canvas = false;
                    } else if ctx.input(|i| i.pointer.primary_clicked())
                        && let Some((cx, cy)) = stage_out.cursor_doc_px
                        && let Some(doc_id) = state.active_doc_id
                    {
                        let mut px = [0u8; 4];
                        if let Ok(store) = self.doc_store.read()
                            && let Some(d) = store.get(doc_id)
                        {
                            d.composite_rect(cx, cy, 1, 1, &mut px);
                        }
                        let rgb = [px[0], px[1], px[2]];
                        self.quick_color.push_recent(rgb);
                        self.quick_color.picking_from_canvas = false;
                        let rgba = [rgb[0], rgb[1], rgb[2], 255];
                        match self.quick_color.target {
                            ColorPickerTarget::Background => {
                                all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::SetBackgroundColor { rgba },
                                ));
                            }
                            _ => {
                                all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::SetForegroundColor { rgba },
                                ));
                            }
                        }
                    }
                } else {
                    if let Some((pos, doc_px)) = stage_out.context_menu_click {
                        self.active_menu = None;
                        self.canvas_ctx_anchor = pos;
                        self.canvas_ctx_doc_px = doc_px;
                        self.canvas_ctx_open = true;
                    }
                    all_intents.extend(stage_out.intents);
                }
            });

        all_intents.extend(components::quick_color::render_quick_color_popover(
            &ctx,
            &state,
            &mut self.quick_color,
        ));

        let settings_was_open = self.prefs.show_settings_dialog;
        let settings_out =
            render_editor_settings_dialog(&ctx, &mut self.prefs, &mut self.config, &mut semantics);
        if settings_was_open && !self.prefs.show_settings_dialog {
            self.plugin_bridge.ensure_discovered(true);
        }
        if settings_out.config_changed || prefs_changed {
            self.apply_config_if_dirty(&ctx);
        }
        if let Some(role) = settings_out.browse_companion_role {
            self.pending_companion_role = Some(role);
            let title = match role {
                EditorCompanionRole::Viewer => "Choose Image Viewer Executable",
                EditorCompanionRole::Manager => "Choose File / Image Manager Executable",
            };
            let _ = self.companion_app_dialog.pick_executable(&ctx, title, None);
        }
        if settings_out.browse_custom_font {
            let _ = self.custom_font_dialog.pick_file(
                &ctx,
                "Choose UI Font File",
                None,
                vec![FileFilterSpec::new("Font Files", &["ttf", "otf", "ttc"])],
            );
        }
        if settings_out.browse_install_plugin {
            let _ = self.install_plugin_dialog.pick_folder(
                &ctx,
                "Select Plugin Folder (containing plugin.json)",
                None,
            );
        }

        if self.new_doc_modal_open {
            let mut open = true;
            let mut want_refresh_clipboard = false;
            let mut want_load_source_url: Option<String> = None;
            let footer = DialogFooterSpec::custom(
                vec![DialogFooterButton::new(
                    DialogAction::RestoreDefault,
                    "Restore Default",
                    ButtonVariant::Secondary,
                )],
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Create", ButtonVariant::Primary),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out =
                modal_dialog_with_footer(&ctx, "New Document", 430.0, &mut open, &footer, |ui| {
                    setting_row(ui, "Title", |ui, w| {
                        ui.add_sized(
                            Vec2::new(w, DesignTokens::CONTROL_HEIGHT),
                            TextEdit::singleline(&mut self.new_doc_title).hint_text("Untitled"),
                        );
                    });
                    setting_row(ui, "Preset", |ui, w| {
                        let cur = (self.new_doc_width, self.new_doc_height);
                        let is_clip = self.new_doc_clipboard_dims.is_some_and(|(cw, ch)| {
                            (cw.clamp(16, 16_384), ch.clamp(16, 16_384)) == cur
                        });
                        let preset_label = if is_clip {
                            format!("Clipboard · {} × {}", cur.0, cur.1)
                        } else {
                            comp_egui_kit::PAPER_PRESETS
                                .iter()
                                .chain(comp_egui_kit::STANDARD_SIZE_PRESETS.iter())
                                .chain(comp_egui_kit::LORA_1024.iter())
                                .chain(comp_egui_kit::LORA_768.iter())
                                .find(|p| (p.width, p.height) == cur)
                                .map_or_else(
                                    || format!("Custom · {} × {}", cur.0, cur.1),
                                    |p| format!("{} · {}", p.label, p.dimensions_text()),
                                )
                        };
                        let pal = active_palette(ui.ctx());
                        egui::ComboBox::from_id_salt("new-doc-size-preset")
                            .width(w)
                            .truncate()
                            .selected_text(&preset_label)
                            .show_ui(ui, |ui| {
                                if let Some((cw, ch)) = self.new_doc_clipboard_dims {
                                    let lbl = format!("Clipboard · {cw} × {ch}");
                                    if ui.selectable_label(is_clip, lbl).clicked() {
                                        self.new_doc_width = cw.clamp(16, 16_384);
                                        self.new_doc_height = ch.clamp(16, 16_384);
                                        self.new_doc_paste_clipboard = true;
                                    }
                                    ui.separator();
                                }
                                ui.label(
                                    egui::RichText::new("Paper (300 DPI)")
                                        .size(DesignTokens::TEXT_CAPTION)
                                        .color(pal.text_muted),
                                );
                                for p in &comp_egui_kit::PAPER_PRESETS {
                                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                                    if ui
                                        .selectable_label((p.width, p.height) == cur, lbl)
                                        .clicked()
                                    {
                                        self.new_doc_width = p.width;
                                        self.new_doc_height = p.height;
                                    }
                                }
                                ui.separator();
                                ui.label(
                                    egui::RichText::new("Standard")
                                        .size(DesignTokens::TEXT_CAPTION)
                                        .color(pal.text_muted),
                                );
                                for p in &comp_egui_kit::STANDARD_SIZE_PRESETS {
                                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                                    if ui
                                        .selectable_label((p.width, p.height) == cur, lbl)
                                        .clicked()
                                    {
                                        self.new_doc_width = p.width;
                                        self.new_doc_height = p.height;
                                    }
                                }
                                ui.separator();
                                ui.label(
                                    egui::RichText::new("1024 Bucket")
                                        .size(DesignTokens::TEXT_CAPTION)
                                        .color(pal.text_muted),
                                );
                                for p in &comp_egui_kit::LORA_1024 {
                                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                                    if ui
                                        .selectable_label((p.width, p.height) == cur, lbl)
                                        .clicked()
                                    {
                                        self.new_doc_width = p.width;
                                        self.new_doc_height = p.height;
                                    }
                                }
                                ui.separator();
                                ui.label(
                                    egui::RichText::new("768 Bucket")
                                        .size(DesignTokens::TEXT_CAPTION)
                                        .color(pal.text_muted),
                                );
                                for p in &comp_egui_kit::LORA_768 {
                                    let lbl = format!("{} · {}", p.label, p.dimensions_text());
                                    if ui
                                        .selectable_label((p.width, p.height) == cur, lbl)
                                        .clicked()
                                    {
                                        self.new_doc_width = p.width;
                                        self.new_doc_height = p.height;
                                    }
                                }
                            });
                    });
                    setting_dimensions_row(
                        ui,
                        "Dimensions",
                        &mut self.new_doc_width,
                        16..=16_384,
                        &mut self.new_doc_height,
                        16..=16_384,
                        "px",
                    );
                    setting_row(ui, "Background", |ui, w| {
                        let bg_label = match self.new_doc_bg {
                            None => "Transparent".to_owned(),
                            Some([255, 255, 255]) => "White".to_owned(),
                            Some([0, 0, 0]) => "Black".to_owned(),
                            Some([r, g, b]) => format!("Custom #{r:02X}{g:02X}{b:02X}"),
                        };
                        egui::ComboBox::from_id_salt("new-doc-bg-combo")
                            .width(w)
                            .selected_text(bg_label)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(self.new_doc_bg.is_none(), "Transparent")
                                    .clicked()
                                {
                                    self.new_doc_bg = None;
                                }
                                if ui
                                    .selectable_label(
                                        self.new_doc_bg == Some([255, 255, 255]),
                                        "White",
                                    )
                                    .clicked()
                                {
                                    self.new_doc_bg = Some([255, 255, 255]);
                                }
                                if ui
                                    .selectable_label(self.new_doc_bg == Some([0, 0, 0]), "Black")
                                    .clicked()
                                {
                                    self.new_doc_bg = Some([0, 0, 0]);
                                }
                                if ui.selectable_label(false, "Custom…").clicked() {
                                    all_intents.push(EditorUiIntent::OpenColorPicker(
                                        ColorPickerTarget::NewDocBackground,
                                    ));
                                }
                            });
                    });
                    setting_row(ui, "Clipboard", |ui, w| {
                        ui.horizontal(|ui| {
                            let btn_label = if let Some((cw, ch)) = self.new_doc_clipboard_dims {
                                format!("Use Size ({cw} × {ch})")
                            } else {
                                "No Image".to_owned()
                            };
                            let btn_w = (w - 68.0).max(80.0);
                            if ui
                                .add_enabled(
                                    self.new_doc_clipboard_dims.is_some(),
                                    egui::Button::new(btn_label)
                                        .min_size(Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT)),
                                )
                                .clicked()
                                && let Some((cw, ch)) = self.new_doc_clipboard_dims
                            {
                                self.new_doc_width = cw.clamp(16, 16_384);
                                self.new_doc_height = ch.clamp(16, 16_384);
                                self.new_doc_paste_clipboard = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new("Refresh")
                                        .min_size(Vec2::new(60.0, DesignTokens::CONTROL_HEIGHT)),
                                )
                                .clicked()
                            {
                                want_refresh_clipboard = true;
                            }
                        });
                    });
                    setting_row(ui, "Image URL / File", |ui, w| {
                        ui.horizontal(|ui| {
                            let ed_w = (w - 58.0).max(80.0);
                            ui.add_sized(
                                Vec2::new(ed_w, DesignTokens::CONTROL_HEIGHT),
                                TextEdit::singleline(&mut self.new_doc_source_input)
                                    .hint_text("https://… or file:///…"),
                            );
                            let has_src = !self.new_doc_source_input.trim().is_empty();
                            if ui
                                .add_enabled(
                                    has_src,
                                    egui::Button::new("Load")
                                        .min_size(Vec2::new(50.0, DesignTokens::CONTROL_HEIGHT)),
                                )
                                .clicked()
                            {
                                want_load_source_url =
                                    Some(self.new_doc_source_input.trim().to_owned());
                            }
                        });
                    });
                    setting_toggle_row(
                        ui,
                        "Paste Image",
                        &mut self.new_doc_paste_clipboard,
                        "As Layer 1",
                    );
                });

            if want_refresh_clipboard {
                self.probe_clipboard_for_new_doc();
            }
            if let Some(raw_src) = want_load_source_url {
                match clipboard_import::parse_external_image_source(&raw_src) {
                    Some(clipboard_import::ExternalImageSource::LocalFile(path)) => {
                        match clipboard_import::decode_local_image_file(&path) {
                            Ok(img) => {
                                if set_shared_clipboard_rgba8(
                                    &self.clipboard_slot,
                                    img.width,
                                    img.height,
                                    img.rgba8,
                                ) {
                                    self.new_doc_clipboard_dims = Some((img.width, img.height));
                                    self.new_doc_clipboard_label = Some(img.source_label);
                                    self.new_doc_width = img.width.clamp(16, 16_384);
                                    self.new_doc_height = img.height.clamp(16, 16_384);
                                    self.new_doc_paste_clipboard = true;
                                    self.status_is_error = false;
                                    self.status_notice = Some(format!(
                                        "Loaded {} ({} × {} px)",
                                        path.display(),
                                        img.width,
                                        img.height
                                    ));
                                }
                            }
                            Err(e) => {
                                self.status_is_error = true;
                                self.status_notice = Some(e);
                            }
                        }
                    }
                    Some(clipboard_import::ExternalImageSource::RemoteUrl(url)) => {
                        self.status_is_error = false;
                        self.status_notice = Some("Fetching image from URL…".to_owned());
                        let rx = clipboard_import::spawn_url_image_fetch(url, ctx.clone());
                        self.pending_url_fetch =
                            Some((PendingUrlFetchTarget::ProbeNewDocModal, rx));
                    }
                    None => {
                        self.status_is_error = true;
                        self.status_notice =
                            Some("Enter a valid http(s):// URL or file:/// path".to_owned());
                    }
                }
            }

            match out.as_ref().and_then(|o| o.action) {
                Some(DialogAction::RestoreDefault) => {
                    self.new_doc_title.clear();
                    self.new_doc_width = self.config.workspace.default_doc_width;
                    self.new_doc_height = self.config.workspace.default_doc_height;
                    self.new_doc_bg = None;
                    self.new_doc_paste_clipboard = false;
                    self.new_doc_source_input.clear();
                }
                Some(DialogAction::Ok) => {
                    let title = if self.new_doc_title.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_doc_title.trim().to_owned())
                    };
                    let raw_src = self.new_doc_source_input.trim().to_owned();
                    let pasted_via_url = if self.new_doc_paste_clipboard && !raw_src.is_empty() {
                        match clipboard_import::parse_external_image_source(&raw_src) {
                            Some(clipboard_import::ExternalImageSource::RemoteUrl(url))
                                if self.new_doc_clipboard_dims.is_none() =>
                            {
                                self.status_is_error = false;
                                self.status_notice = Some("Fetching image from URL…".to_owned());
                                let rx = clipboard_import::spawn_url_image_fetch(url, ctx.clone());
                                self.pending_url_fetch = Some((
                                    PendingUrlFetchTarget::NewDocFromImage {
                                        title: title.clone(),
                                        width: Some(self.new_doc_width),
                                        height: Some(self.new_doc_height),
                                        background: self.new_doc_bg,
                                    },
                                    rx,
                                ));
                                true
                            }
                            Some(clipboard_import::ExternalImageSource::LocalFile(path))
                                if self.new_doc_clipboard_dims.is_none() =>
                            {
                                if let Ok(img) = clipboard_import::decode_local_image_file(&path)
                                    && set_shared_clipboard_rgba8(
                                        &self.clipboard_slot,
                                        img.width,
                                        img.height,
                                        img.rgba8,
                                    )
                                {
                                    self.new_doc_clipboard_dims = Some((img.width, img.height));
                                    self.new_doc_clipboard_label = Some(img.source_label);
                                }
                                false
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };
                    if !pasted_via_url {
                        self.pending_new_doc_bg = self.new_doc_bg;
                        if self.new_doc_paste_clipboard
                            && let Some((cw, ch)) = self.new_doc_clipboard_dims
                        {
                            self.pending_paste_after_new_doc = Some((
                                "Pasted Layer".to_owned(),
                                cw,
                                ch,
                                self.new_doc_clipboard_label.clone(),
                            ));
                        }
                        all_intents.push(EditorUiIntent::Command(EditorCommand::NewDocument {
                            title,
                            width: self.new_doc_width,
                            height: self.new_doc_height,
                        }));
                        self.fit_requested = true;
                    }
                    self.new_doc_modal_open = false;
                }
                Some(DialogAction::Cancel) => {
                    self.new_doc_modal_open = false;
                }
                _ if !open => {
                    self.new_doc_modal_open = false;
                }
                _ => {}
            }
        }

        if self.new_layer_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let footer = DialogFooterSpec::ok_cancel("Create", "Cancel");
            let out =
                modal_dialog_with_footer(&ctx, "New Layer", 340.0, &mut open, &footer, |ui| {
                    setting_row(ui, "Name", |ui, ctrl_w| {
                        let ed = ui.add(
                            TextEdit::singleline(&mut self.new_layer_name).desired_width(ctrl_w),
                        );
                        if ed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    });
                    setting_row(ui, "Blend Mode", |ui, ctrl_w| {
                        egui::ComboBox::from_id_salt("new_layer_blend_cb")
                            .width(ctrl_w)
                            .selected_text(self.new_layer_blend.label())
                            .show_ui(ui, |ui| {
                                for mode in BlendMode::ALL {
                                    ui.selectable_value(
                                        &mut self.new_layer_blend,
                                        mode,
                                        mode.label(),
                                    );
                                }
                            });
                    });
                    labeled_scrubber(
                        ui,
                        &mut self.new_layer_opacity_pct,
                        &ScrubberSpec {
                            id_salt: "new_layer_opacity_scrub",
                            label: "Opacity",
                            min: 0.0,
                            max: 100.0,
                            default_value: 100.0,
                            step: 1.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                    setting_toggle_row(ui, "Clip to Layer Below", &mut self.new_layer_clipped, "");
                });
            let act = out.as_ref().and_then(|o| o.action);
            if enter_confirm || act == Some(DialogAction::Ok) {
                let trimmed = self.new_layer_name.trim();
                all_intents.push(EditorUiIntent::Command(
                    EditorCommand::AddLayerWithOptions {
                        name: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                        blend_mode: self.new_layer_blend,
                        opacity: (self.new_layer_opacity_pct / 100.0).clamp(0.0, 1.0),
                        clipped_to_below: self.new_layer_clipped,
                    },
                ));
                self.new_layer_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.new_layer_modal_open = false;
            }
        }

        if self.rename_layer_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let can_confirm = !self.rename_layer_input.trim().is_empty();
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Rename", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out =
                modal_dialog_with_footer(&ctx, "Rename Layer", 320.0, &mut open, &footer, |ui| {
                    let ed = ui.add(
                        TextEdit::singleline(&mut self.rename_layer_input)
                            .desired_width(f32::INFINITY),
                    );
                    if self.rename_layer_just_opened {
                        ed.request_focus();
                        self.rename_layer_just_opened = false;
                    }
                    if ed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        enter_confirm = true;
                    }
                });
            let act = out.as_ref().and_then(|o| o.action);
            if (enter_confirm || act == Some(DialogAction::Ok))
                && can_confirm
                && let Some(layer_id) = self.rename_layer_id
            {
                all_intents.push(EditorUiIntent::Command(EditorCommand::RenameLayer {
                    layer_id,
                    name: self.rename_layer_input.trim().to_owned(),
                }));
                self.rename_layer_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.rename_layer_modal_open = false;
            }
        }

        if self.rename_doc_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let title = if self.rename_doc_is_file {
                "Rename File"
            } else {
                "Rename Tab"
            };
            let can_confirm = !self.rename_doc_input.trim().is_empty();
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Rename", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out = modal_dialog_with_footer_opts(
                &ctx,
                title,
                360.0,
                &mut open,
                &footer,
                ModalDialogOptions {
                    id_salt: Some("editor_rename_doc_modal"),
                    ..Default::default()
                },
                |ui| {
                    let ed = ui.add(
                        TextEdit::singleline(&mut self.rename_doc_input)
                            .desired_width(f32::INFINITY),
                    );
                    if self.rename_doc_just_opened {
                        ed.request_focus();
                        self.rename_doc_just_opened = false;
                    }
                    if ed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        enter_confirm = true;
                    }
                },
            );
            let act = out.as_ref().and_then(|o| o.action);
            if (enter_confirm || act == Some(DialogAction::Ok))
                && can_confirm
                && let Some(doc_id) = self.rename_doc_id
            {
                let trimmed = self.rename_doc_input.trim().to_owned();
                let cmd = if self.rename_doc_is_file {
                    EditorCommand::RenameDocumentFile {
                        doc_id: Some(doc_id),
                        new_file_name: trimmed,
                    }
                } else {
                    EditorCommand::RenameDocument {
                        doc_id: Some(doc_id),
                        title: trimmed,
                    }
                };
                all_intents.push(EditorUiIntent::Command(cmd));
                self.rename_doc_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.rename_doc_modal_open = false;
            }
        }

        if self.grid_options_modal_open {
            let mut open = true;
            let draft_changed = self.grid_options_draft.show_grid != state.show_grid
                || self.grid_options_draft.spacing_px != state.grid_spacing_px
                || self.grid_options_draft.subdivisions != state.grid_subdivisions
                || self.grid_options_draft.style != state.grid_style
                || self.grid_options_draft.color != state.grid_color
                || self.grid_options_draft.opacity_pct != state.grid_opacity_pct
                || self.grid_options_draft.snap_tolerance_pt != state.snap_tolerance_pt;
            let footer = DialogFooterSpec::restore_ok_cancel_apply(draft_changed);
            let out =
                modal_dialog_with_footer(&ctx, "Grid Options", 400.0, &mut open, &footer, |ui| {
                    setting_toggle_row(ui, "Show Grid", &mut self.grid_options_draft.show_grid, "");
                    let mut spacing_f = self.grid_options_draft.spacing_px as f32;
                    labeled_scrubber(
                        ui,
                        &mut spacing_f,
                        &ScrubberSpec {
                            id_salt: "grid_opt_spacing",
                            label: "Gridline Every",
                            min: 4.0,
                            max: 512.0,
                            default_value: 32.0,
                            step: 4.0,
                            decimals: 0,
                            suffix: " px",
                        },
                    );
                    self.grid_options_draft.spacing_px = spacing_f.round().clamp(4.0, 512.0) as u32;

                    let mut subdiv_f = f32::from(self.grid_options_draft.subdivisions);
                    labeled_scrubber(
                        ui,
                        &mut subdiv_f,
                        &ScrubberSpec {
                            id_salt: "grid_opt_subdiv",
                            label: "Subdivisions",
                            min: 1.0,
                            max: 16.0,
                            default_value: 4.0,
                            step: 1.0,
                            decimals: 0,
                            suffix: "",
                        },
                    );
                    self.grid_options_draft.subdivisions = subdiv_f.round().clamp(1.0, 16.0) as u8;

                    setting_row(ui, "Style", |ui, ctrl_w| {
                        let segs = [
                            SegmentOption {
                                id: "grid-style-lines",
                                label: "Lines",
                                icon: None,
                                tooltip: "Solid grid lines",
                            },
                            SegmentOption {
                                id: "grid-style-dashed",
                                label: "Dashed",
                                icon: None,
                                tooltip: "Dashed grid lines",
                            },
                            SegmentOption {
                                id: "grid-style-dots",
                                label: "Dots",
                                icon: None,
                                tooltip: "Dots at grid intersections",
                            },
                        ];
                        let sel = GridStyle::ALL
                            .iter()
                            .position(|&s| s == self.grid_options_draft.style)
                            .unwrap_or(0);
                        let seg_out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = seg_out.clicked_index {
                            self.grid_options_draft.style = GridStyle::ALL[idx];
                        }
                    });

                    setting_row(ui, "Color", |ui, ctrl_w| {
                        let presets: [(&str, [u8; 3]); 6] = [
                            ("Blue (#78A0DC)", [120, 160, 220]),
                            ("Cyan (#38BDF8)", [56, 189, 248]),
                            ("Light Gray (#C8C8D0)", [200, 200, 208]),
                            ("Dark Gray (#505058)", [80, 80, 88]),
                            ("White (#FFFFFF)", [255, 255, 255]),
                            ("Red (#F87171)", [248, 113, 113]),
                        ];
                        let cur = self.grid_options_draft.color;
                        let sel_label = presets
                            .iter()
                            .find(|(_, rgb)| *rgb == cur)
                            .map(|(name, _)| (*name).to_owned())
                            .unwrap_or_else(|| {
                                format!("Custom #{:02X}{:02X}{:02X}", cur[0], cur[1], cur[2])
                            });
                        egui::ComboBox::from_id_salt("grid_opt_color_cb")
                            .width(ctrl_w)
                            .selected_text(sel_label)
                            .show_ui(ui, |ui| {
                                for &(name, rgb) in &presets {
                                    if ui.selectable_label(cur == rgb, name).clicked() {
                                        self.grid_options_draft.color = rgb;
                                    }
                                }
                                if ui.selectable_label(false, "Custom…").clicked() {
                                    all_intents.push(EditorUiIntent::OpenColorPicker(
                                        ColorPickerTarget::GridColor,
                                    ));
                                }
                            });
                    });

                    let mut opacity_f = f32::from(self.grid_options_draft.opacity_pct);
                    labeled_scrubber(
                        ui,
                        &mut opacity_f,
                        &ScrubberSpec {
                            id_salt: "grid_opt_opacity",
                            label: "Opacity",
                            min: 5.0,
                            max: 100.0,
                            default_value: 35.0,
                            step: 5.0,
                            decimals: 0,
                            suffix: " %",
                        },
                    );
                    self.grid_options_draft.opacity_pct = opacity_f.round().clamp(5.0, 100.0) as u8;

                    let mut snap_tol_f = f32::from(self.grid_options_draft.snap_tolerance_pt);
                    labeled_scrubber(
                        ui,
                        &mut snap_tol_f,
                        &ScrubberSpec {
                            id_salt: "grid_opt_snap_tol",
                            label: "Snap Tolerance",
                            min: 2.0,
                            max: 24.0,
                            default_value: 8.0,
                            step: 1.0,
                            decimals: 0,
                            suffix: " pt",
                        },
                    );
                    self.grid_options_draft.snap_tolerance_pt =
                        snap_tol_f.round().clamp(2.0, 24.0) as u8;
                });

            let apply_grid_draft =
                |draft: &GridOptionsDraft,
                 state: &EditorState,
                 intents: &mut Vec<EditorUiIntent>| {
                    if draft.show_grid != state.show_grid {
                        intents.push(EditorUiIntent::Command(EditorCommand::ToggleGrid));
                    }
                    intents.push(EditorUiIntent::Command(EditorCommand::SetGridOptions {
                        spacing_px: draft.spacing_px,
                        subdivisions: draft.subdivisions,
                        style: draft.style,
                        color: draft.color,
                        opacity_pct: draft.opacity_pct,
                    }));
                    if draft.snap_tolerance_pt != state.snap_tolerance_pt {
                        intents.push(EditorUiIntent::Command(EditorCommand::SetSnapOptions {
                            enabled: state.snap_enabled,
                            to_grid: state.snap_to_grid,
                            to_guides: state.snap_to_guides,
                            to_canvas: state.snap_to_canvas,
                            to_layers: state.snap_to_layers,
                            tolerance_pt: draft.snap_tolerance_pt,
                        }));
                    }
                };

            match out.as_ref().and_then(|o| o.action) {
                Some(DialogAction::RestoreDefault) => {
                    self.grid_options_draft = GridOptionsDraft::default();
                }
                Some(DialogAction::Apply) => {
                    apply_grid_draft(&self.grid_options_draft, &state, &mut all_intents);
                }
                Some(DialogAction::Ok) => {
                    apply_grid_draft(&self.grid_options_draft, &state, &mut all_intents);
                    self.grid_options_modal_open = false;
                }
                Some(DialogAction::Cancel) => {
                    self.grid_options_modal_open = false;
                }
                _ if !open => {
                    self.grid_options_modal_open = false;
                }
                _ => {}
            }
        }

        if self.new_guide_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let parsed_val = self.new_guide_position_input.trim().parse::<f32>().ok();
            let can_confirm = parsed_val.is_some() && state.active_document().is_some();
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Add Guide", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out =
                modal_dialog_with_footer(&ctx, "New Guide", 360.0, &mut open, &footer, |ui| {
                    setting_row(ui, "Orientation", |ui, ctrl_w| {
                        let segs = [
                            SegmentOption {
                                id: "guide-orient-h",
                                label: "Horizontal",
                                icon: None,
                                tooltip: "Horizontal guide (Y position)",
                            },
                            SegmentOption {
                                id: "guide-orient-v",
                                label: "Vertical",
                                icon: None,
                                tooltip: "Vertical guide (X position)",
                            },
                        ];
                        let sel = match self.new_guide_orientation {
                            GuideOrientation::Horizontal => 0,
                            GuideOrientation::Vertical => 1,
                        };
                        let seg_out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = seg_out.clicked_index {
                            self.new_guide_orientation = if idx == 0 {
                                GuideOrientation::Horizontal
                            } else {
                                GuideOrientation::Vertical
                            };
                        }
                    });
                    setting_row(ui, "Unit", |ui, ctrl_w| {
                        let segs = [
                            SegmentOption {
                                id: "guide-unit-pct",
                                label: "Percent (%)",
                                icon: None,
                                tooltip: "Percentage of canvas width/height",
                            },
                            SegmentOption {
                                id: "guide-unit-px",
                                label: "Pixels (px)",
                                icon: None,
                                tooltip: "Exact document pixel coordinate",
                            },
                        ];
                        let sel = if self.new_guide_unit_percent { 0 } else { 1 };
                        let seg_out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = seg_out.clicked_index {
                            let new_is_pct = idx == 0;
                            if new_is_pct != self.new_guide_unit_percent {
                                if let Some(doc) = state.active_document()
                                    && let Ok(v) =
                                        self.new_guide_position_input.trim().parse::<f32>()
                                {
                                    let dim = match self.new_guide_orientation {
                                        GuideOrientation::Horizontal => doc.height as f32,
                                        GuideOrientation::Vertical => doc.width as f32,
                                    };
                                    if dim > 0.0 {
                                        let converted = if new_is_pct {
                                            (v / dim) * 100.0
                                        } else {
                                            (v / 100.0) * dim
                                        };
                                        self.new_guide_position_input = format!("{converted:.0}");
                                    }
                                }
                                self.new_guide_unit_percent = new_is_pct;
                            }
                        }
                    });
                    setting_row(ui, "Position", |ui, ctrl_w| {
                        let ed = ui.add_sized(
                            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                            TextEdit::singleline(&mut self.new_guide_position_input).hint_text(
                                if self.new_guide_unit_percent {
                                    "50"
                                } else {
                                    "960"
                                },
                            ),
                        );
                        if ed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    });
                });

            let act = out.as_ref().and_then(|o| o.action);
            if (enter_confirm || act == Some(DialogAction::Ok))
                && let Some(val) = parsed_val
                && let Some(doc) = state.active_document()
            {
                let pos_px = if self.new_guide_unit_percent {
                    let dim = match self.new_guide_orientation {
                        GuideOrientation::Horizontal => doc.height as f32,
                        GuideOrientation::Vertical => doc.width as f32,
                    };
                    (val / 100.0) * dim
                } else {
                    val
                };
                if !state.show_guides {
                    all_intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides));
                }
                all_intents.push(EditorUiIntent::Command(EditorCommand::AddGuide {
                    orientation: self.new_guide_orientation,
                    position_px: pos_px,
                }));
                self.new_guide_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.new_guide_modal_open = false;
            }
        }

        if self.fill_sel_modal_open {
            let mut open = true;
            let footer = DialogFooterSpec::ok_cancel("Apply", "Cancel");
            let out = modal_dialog_with_footer_opts(
                &ctx,
                "Fill Selection",
                330.0,
                &mut open,
                &footer,
                ModalDialogOptions {
                    id_salt: Some("editor_fill_selection_modal"),
                    fixed_height: None,
                    auto_fit_height: true,
                    transparent_backdrop: true,
                },
                |ui| {
                    let sources = [
                        (0u8, "Foreground Color"),
                        (1, "Background Color"),
                        (2, "Black"),
                        (3, "50% Gray"),
                        (4, "White"),
                        (5, "Custom Color"),
                    ];
                    let cur_lbl = sources
                        .iter()
                        .find(|(k, _)| *k == self.fill_sel_source)
                        .map_or("Foreground Color", |(_, l)| *l);
                    setting_row(ui, "Contents", |ui, w| {
                        egui::ComboBox::from_id_salt("fill_sel_contents")
                            .width(w)
                            .selected_text(cur_lbl)
                            .show_ui(ui, |ui| {
                                for &(k, lbl) in &sources {
                                    ui.selectable_value(&mut self.fill_sel_source, k, lbl);
                                }
                            });
                    });
                    if self.fill_sel_source == 5 {
                        setting_row(ui, "Color", |ui, _w| {
                            let mut c = egui::Color32::from_rgb(
                                self.fill_sel_custom_rgb[0],
                                self.fill_sel_custom_rgb[1],
                                self.fill_sel_custom_rgb[2],
                            );
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                self.fill_sel_custom_rgb = [c.r(), c.g(), c.b()];
                            }
                        });
                    }
                    setting_row(ui, "Opacity", |ui, w| {
                        ui.set_width(w);
                        labeled_scrubber(
                            ui,
                            &mut self.fill_sel_opacity_pct,
                            &ScrubberSpec {
                                id_salt: "fill_sel_opacity",
                                label: "",
                                min: 1.0,
                                max: 100.0,
                                default_value: 100.0,
                                step: 1.0,
                                decimals: 0,
                                suffix: "%",
                            },
                        );
                    });
                },
            );
            match out.and_then(|o| o.action) {
                Some(DialogAction::Ok) => {
                    let rgb = match self.fill_sel_source {
                        0 => [state.fg_color[0], state.fg_color[1], state.fg_color[2]],
                        1 => [state.bg_color[0], state.bg_color[1], state.bg_color[2]],
                        2 => [0, 0, 0],
                        3 => [128, 128, 128],
                        4 => [255, 255, 255],
                        _ => self.fill_sel_custom_rgb,
                    };
                    let alpha = (self.fill_sel_opacity_pct.clamp(1.0, 100.0) * 2.55).round() as u8;
                    all_intents.push(EditorUiIntent::Command(EditorCommand::FillSelection {
                        rgba: [rgb[0], rgb[1], rgb[2], alpha],
                    }));
                    self.fill_sel_modal_open = false;
                }
                Some(DialogAction::Cancel) => {
                    self.fill_sel_modal_open = false;
                }
                _ if !open => {
                    self.fill_sel_modal_open = false;
                }
                _ => {}
            }
        }

        if self.stroke_sel_modal_open {
            let mut open = true;
            let footer = DialogFooterSpec::ok_cancel("Apply", "Cancel");
            let out = modal_dialog_with_footer_opts(
                &ctx,
                "Stroke Selection",
                340.0,
                &mut open,
                &footer,
                ModalDialogOptions {
                    id_salt: Some("editor_stroke_selection_modal"),
                    fixed_height: None,
                    auto_fit_height: true,
                    transparent_backdrop: true,
                },
                |ui| {
                    setting_row(ui, "Width", |ui, w| {
                        ui.set_width(w);
                        labeled_scrubber(
                            ui,
                            &mut self.stroke_sel_width_px,
                            &ScrubberSpec {
                                id_salt: "stroke_sel_width",
                                label: "",
                                min: 1.0,
                                max: 200.0,
                                default_value: 2.0,
                                step: 1.0,
                                decimals: 0,
                                suffix: " px",
                            },
                        );
                    });
                    let sources = [
                        (0u8, "Foreground Color"),
                        (1, "Background Color"),
                        (2, "Black"),
                        (3, "White"),
                        (4, "Custom Color"),
                    ];
                    let cur_lbl = sources
                        .iter()
                        .find(|(k, _)| *k == self.stroke_sel_source)
                        .map_or("Foreground Color", |(_, l)| *l);
                    setting_row(ui, "Color", |ui, w| {
                        egui::ComboBox::from_id_salt("stroke_sel_color")
                            .width(w)
                            .selected_text(cur_lbl)
                            .show_ui(ui, |ui| {
                                for &(k, lbl) in &sources {
                                    ui.selectable_value(&mut self.stroke_sel_source, k, lbl);
                                }
                            });
                    });
                    if self.stroke_sel_source == 4 {
                        setting_row(ui, "Custom", |ui, _w| {
                            let mut c = egui::Color32::from_rgb(
                                self.stroke_sel_custom_rgb[0],
                                self.stroke_sel_custom_rgb[1],
                                self.stroke_sel_custom_rgb[2],
                            );
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                self.stroke_sel_custom_rgb = [c.r(), c.g(), c.b()];
                            }
                        });
                    }
                    setting_row(ui, "Location", |ui, w| {
                        let pos_idx = match self.stroke_sel_position {
                            editor_protocol::SelectionStrokePosition::Inside => 0,
                            editor_protocol::SelectionStrokePosition::Center => 1,
                            editor_protocol::SelectionStrokePosition::Outside => 2,
                        };
                        let opts = [
                            comp_egui_kit::SegmentOption {
                                id: "stroke-loc-inside",
                                label: "Inside",
                                icon: None,
                                tooltip: "",
                            },
                            comp_egui_kit::SegmentOption {
                                id: "stroke-loc-center",
                                label: "Center",
                                icon: None,
                                tooltip: "",
                            },
                            comp_egui_kit::SegmentOption {
                                id: "stroke-loc-outside",
                                label: "Outside",
                                icon: None,
                                tooltip: "",
                            },
                        ];
                        let seg = comp_egui_kit::segmented_control_sized(
                            ui,
                            &opts,
                            pos_idx,
                            w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = seg.clicked_index {
                            self.stroke_sel_position = match idx {
                                0 => editor_protocol::SelectionStrokePosition::Inside,
                                2 => editor_protocol::SelectionStrokePosition::Outside,
                                _ => editor_protocol::SelectionStrokePosition::Center,
                            };
                        }
                    });
                    setting_row(ui, "Opacity", |ui, w| {
                        ui.set_width(w);
                        labeled_scrubber(
                            ui,
                            &mut self.stroke_sel_opacity_pct,
                            &ScrubberSpec {
                                id_salt: "stroke_sel_opacity",
                                label: "",
                                min: 1.0,
                                max: 100.0,
                                default_value: 100.0,
                                step: 1.0,
                                decimals: 0,
                                suffix: "%",
                            },
                        );
                    });
                },
            );
            match out.and_then(|o| o.action) {
                Some(DialogAction::Ok) => {
                    let rgb = match self.stroke_sel_source {
                        0 => [state.fg_color[0], state.fg_color[1], state.fg_color[2]],
                        1 => [state.bg_color[0], state.bg_color[1], state.bg_color[2]],
                        2 => [0, 0, 0],
                        3 => [255, 255, 255],
                        _ => self.stroke_sel_custom_rgb,
                    };
                    let alpha =
                        (self.stroke_sel_opacity_pct.clamp(1.0, 100.0) * 2.55).round() as u8;
                    all_intents.push(EditorUiIntent::Command(EditorCommand::StrokeSelection {
                        rgba: [rgb[0], rgb[1], rgb[2], alpha],
                        width_px: self.stroke_sel_width_px.clamp(1.0, 200.0),
                        position: self.stroke_sel_position,
                    }));
                    self.stroke_sel_modal_open = false;
                }
                Some(DialogAction::Cancel) => {
                    self.stroke_sel_modal_open = false;
                }
                _ if !open => {
                    self.stroke_sel_modal_open = false;
                }
                _ => {}
            }
        }

        if self.feather_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let parsed_radius = self
                .feather_radius_input
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 100.0);
            let can_confirm = parsed_radius.is_some()
                && state
                    .active_document()
                    .is_some_and(|d| d.selection.is_some());
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "OK", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out = modal_dialog_with_footer(
                &ctx,
                "Feather Selection",
                340.0,
                &mut open,
                &footer,
                |ui| {
                    setting_row(ui, "Feather Radius (px)", |ui, ctrl_w| {
                        let resp = ui.add_sized(
                            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                            egui::TextEdit::singleline(&mut self.feather_radius_input)
                                .hint_text("0 – 100"),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    });
                },
            );
            let act = out
                .as_ref()
                .and_then(|o| o.action)
                .or(if enter_confirm && can_confirm {
                    Some(DialogAction::Ok)
                } else {
                    None
                });
            if act == Some(DialogAction::Ok)
                && let Some(radius_px) = parsed_radius
            {
                all_intents.push(EditorUiIntent::Command(EditorCommand::FeatherSelection {
                    radius_px,
                }));
                self.feather_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.feather_modal_open = false;
            }
        }

        if self.expand_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let parsed_radius = self
                .expand_radius_input
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|&v| (1..=256).contains(&v));
            let can_confirm = parsed_radius.is_some()
                && state
                    .active_document()
                    .is_some_and(|d| d.selection.is_some());
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "OK", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out = modal_dialog_with_footer(
                &ctx,
                "Expand Selection",
                340.0,
                &mut open,
                &footer,
                |ui| {
                    setting_row(ui, "Expand By (px)", |ui, ctrl_w| {
                        let resp = ui.add_sized(
                            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                            egui::TextEdit::singleline(&mut self.expand_radius_input)
                                .hint_text("1 – 256"),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    });
                },
            );
            let act = out
                .as_ref()
                .and_then(|o| o.action)
                .or(if enter_confirm && can_confirm {
                    Some(DialogAction::Ok)
                } else {
                    None
                });
            if act == Some(DialogAction::Ok)
                && let Some(radius_px) = parsed_radius
            {
                all_intents.push(EditorUiIntent::Command(EditorCommand::ExpandSelection {
                    radius_px,
                }));
                self.expand_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.expand_modal_open = false;
            }
        }

        if self.contract_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let parsed_radius = self
                .contract_radius_input
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|&v| (1..=256).contains(&v));
            let can_confirm = parsed_radius.is_some()
                && state
                    .active_document()
                    .is_some_and(|d| d.selection.is_some());
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "OK", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out = modal_dialog_with_footer(
                &ctx,
                "Contract Selection",
                340.0,
                &mut open,
                &footer,
                |ui| {
                    setting_row(ui, "Contract By (px)", |ui, ctrl_w| {
                        let resp = ui.add_sized(
                            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                            egui::TextEdit::singleline(&mut self.contract_radius_input)
                                .hint_text("1 – 256"),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    });
                },
            );
            let act = out
                .as_ref()
                .and_then(|o| o.action)
                .or(if enter_confirm && can_confirm {
                    Some(DialogAction::Ok)
                } else {
                    None
                });
            if act == Some(DialogAction::Ok)
                && let Some(radius_px) = parsed_radius
            {
                all_intents.push(EditorUiIntent::Command(EditorCommand::ContractSelection {
                    radius_px,
                }));
                self.contract_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.contract_modal_open = false;
            }
        }

        if self.save_sel_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let saved_list: Vec<(u64, String)> = state
                .active_document()
                .map(|d| {
                    d.saved_selections
                        .iter()
                        .map(|s| (s.id, s.name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(oid) = self.save_sel_overwrite_id
                && !saved_list.iter().any(|(id, _)| *id == oid)
            {
                self.save_sel_overwrite_id = None;
            }
            let can_confirm = state
                .active_document()
                .is_some_and(|d| d.selection.is_some());
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Save", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out =
                modal_dialog_with_footer(&ctx, "Save Selection", 380.0, &mut open, &footer, |ui| {
                    setting_row(ui, "Channel", |ui, ctrl_w| {
                        let selected_label = self
                            .save_sel_overwrite_id
                            .and_then(|oid| {
                                saved_list
                                    .iter()
                                    .find(|(id, _)| *id == oid)
                                    .map(|(_, n)| n.as_str())
                            })
                            .unwrap_or("New");
                        egui::ComboBox::from_id_salt("save_sel_channel_combo")
                            .width(ctrl_w)
                            .selected_text(selected_label)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_value(&mut self.save_sel_overwrite_id, None, "New")
                                    .clicked()
                                {
                                    self.save_sel_mode = editor_protocol::SelectionMode::Replace;
                                }
                                for (id, name) in &saved_list {
                                    if ui
                                        .selectable_value(
                                            &mut self.save_sel_overwrite_id,
                                            Some(*id),
                                            name.as_str(),
                                        )
                                        .clicked()
                                    {
                                        self.save_sel_name = name.clone();
                                    }
                                }
                            });
                    });
                    setting_row(ui, "Name", |ui, ctrl_w| {
                        let resp = ui.add_sized(
                            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                            egui::TextEdit::singleline(&mut self.save_sel_name)
                                .hint_text("Selection name"),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            enter_confirm = true;
                        }
                    });
                    let mode_label = match self.save_sel_mode {
                        editor_protocol::SelectionMode::Replace => "Replace Channel",
                        editor_protocol::SelectionMode::Add => "Add to Channel",
                        editor_protocol::SelectionMode::Subtract => "Subtract from Channel",
                        editor_protocol::SelectionMode::Intersect => "Intersect with Channel",
                    };
                    setting_row(ui, "Operation", |ui, ctrl_w| {
                        ui.add_enabled_ui(self.save_sel_overwrite_id.is_some(), |ui| {
                            egui::ComboBox::from_id_salt("save_sel_mode_combo")
                                .width(ctrl_w)
                                .selected_text(mode_label)
                                .show_ui(ui, |ui| {
                                    for (m, lbl) in [
                                        (
                                            editor_protocol::SelectionMode::Replace,
                                            "Replace Channel",
                                        ),
                                        (editor_protocol::SelectionMode::Add, "Add to Channel"),
                                        (
                                            editor_protocol::SelectionMode::Subtract,
                                            "Subtract from Channel",
                                        ),
                                        (
                                            editor_protocol::SelectionMode::Intersect,
                                            "Intersect with Channel",
                                        ),
                                    ] {
                                        ui.selectable_value(&mut self.save_sel_mode, m, lbl);
                                    }
                                });
                        });
                    });
                });
            let act = out
                .as_ref()
                .and_then(|o| o.action)
                .or(if enter_confirm && can_confirm {
                    Some(DialogAction::Ok)
                } else {
                    None
                });
            if act == Some(DialogAction::Ok) && can_confirm {
                all_intents.push(EditorUiIntent::Command(EditorCommand::SaveSelection {
                    name: self.save_sel_name.clone(),
                    overwrite_id: self.save_sel_overwrite_id,
                    mode: self.save_sel_mode,
                }));
                self.save_sel_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.save_sel_modal_open = false;
            }
        }

        if self.load_sel_modal_open {
            let mut open = true;
            let saved_list: Vec<(u64, String)> = state
                .active_document()
                .map(|d| {
                    d.saved_selections
                        .iter()
                        .map(|s| (s.id, s.name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let active_layer_id = state.active_document().and_then(|d| d.active_layer_id);
            if let Some(sid) = self.load_sel_saved_id
                && !saved_list.iter().any(|(id, _)| *id == sid)
            {
                self.load_sel_saved_id = saved_list.first().map(|(id, _)| *id);
            }
            let can_confirm = self.load_sel_saved_id.is_some() || active_layer_id.is_some();
            let can_delete = self.load_sel_saved_id.is_some();
            let mut delete_clicked = false;
            let footer = DialogFooterSpec::custom(
                if can_delete {
                    vec![DialogFooterButton::new(
                        DialogAction::RestoreDefault,
                        "Delete Channel",
                        ButtonVariant::Danger,
                    )]
                } else {
                    Vec::new()
                },
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Load", ButtonVariant::Primary)
                        .with_enabled(can_confirm),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out =
                modal_dialog_with_footer(&ctx, "Load Selection", 380.0, &mut open, &footer, |ui| {
                    setting_row(ui, "Channel", |ui, ctrl_w| {
                        let selected_label = self
                            .load_sel_saved_id
                            .and_then(|sid| {
                                saved_list
                                    .iter()
                                    .find(|(id, _)| *id == sid)
                                    .map(|(_, n)| n.as_str())
                            })
                            .unwrap_or("Active Layer Transparency");
                        egui::ComboBox::from_id_salt("load_sel_channel_combo")
                            .width(ctrl_w)
                            .selected_text(selected_label)
                            .show_ui(ui, |ui| {
                                for (id, name) in &saved_list {
                                    ui.selectable_value(
                                        &mut self.load_sel_saved_id,
                                        Some(*id),
                                        name.as_str(),
                                    );
                                }
                                if active_layer_id.is_some() {
                                    ui.selectable_value(
                                        &mut self.load_sel_saved_id,
                                        None,
                                        "Active Layer Transparency",
                                    );
                                }
                            });
                    });
                    let mode_label = match self.load_sel_mode {
                        editor_protocol::SelectionMode::Replace => "New Selection",
                        editor_protocol::SelectionMode::Add => "Add to Selection",
                        editor_protocol::SelectionMode::Subtract => "Subtract from Selection",
                        editor_protocol::SelectionMode::Intersect => "Intersect with Selection",
                    };
                    setting_row(ui, "Operation", |ui, ctrl_w| {
                        egui::ComboBox::from_id_salt("load_sel_mode_combo")
                            .width(ctrl_w)
                            .selected_text(mode_label)
                            .show_ui(ui, |ui| {
                                for (m, lbl) in [
                                    (editor_protocol::SelectionMode::Replace, "New Selection"),
                                    (editor_protocol::SelectionMode::Add, "Add to Selection"),
                                    (
                                        editor_protocol::SelectionMode::Subtract,
                                        "Subtract from Selection",
                                    ),
                                    (
                                        editor_protocol::SelectionMode::Intersect,
                                        "Intersect with Selection",
                                    ),
                                ] {
                                    ui.selectable_value(&mut self.load_sel_mode, m, lbl);
                                }
                            });
                    });
                    ui.add_enabled_ui(self.load_sel_saved_id.is_some(), |ui| {
                        setting_toggle_row(ui, "Invert", &mut self.load_sel_invert, "");
                    });
                });
            let act = out.as_ref().and_then(|o| o.action);
            if act == Some(DialogAction::RestoreDefault) {
                delete_clicked = true;
            }
            if delete_clicked && let Some(sid) = self.load_sel_saved_id {
                all_intents.push(EditorUiIntent::Command(
                    EditorCommand::DeleteSavedSelection { id: sid },
                ));
            } else if act == Some(DialogAction::Ok) && can_confirm {
                if let Some(sid) = self.load_sel_saved_id {
                    all_intents.push(EditorUiIntent::Command(EditorCommand::LoadSavedSelection {
                        id: sid,
                        mode: self.load_sel_mode,
                        invert: self.load_sel_invert,
                    }));
                } else if let Some(lid) = active_layer_id {
                    all_intents.push(EditorUiIntent::Command(
                        EditorCommand::LoadSelectionFromLayer {
                            layer_id: lid,
                            mode: self.load_sel_mode,
                        },
                    ));
                }
                self.load_sel_modal_open = false;
            } else if act == Some(DialogAction::Cancel) || !open {
                self.load_sel_modal_open = false;
            }
        }

        if self.color_picker_open {
            let cp_out = color_picker_dialog(
                &ctx,
                "editor_color_picker",
                &mut self.color_picker_open,
                &mut self.color_picker_rgb,
            );
            if cp_out.applied {
                let [r, g, b] = cp_out.rgb;
                match self.color_picker_target {
                    ColorPickerTarget::Foreground => {
                        all_intents.push(EditorUiIntent::Command(
                            EditorCommand::SetForegroundColor {
                                rgba: [r, g, b, 255],
                            },
                        ));
                    }
                    ColorPickerTarget::Background => {
                        all_intents.push(EditorUiIntent::Command(
                            EditorCommand::SetBackgroundColor {
                                rgba: [r, g, b, 255],
                            },
                        ));
                    }
                    ColorPickerTarget::CanvasBackground => {
                        all_intents.push(EditorUiIntent::Command(
                            EditorCommand::SetCanvasBackground {
                                color: Some([r, g, b]),
                                visible: true,
                            },
                        ));
                    }
                    ColorPickerTarget::NewDocBackground => {
                        self.new_doc_bg = Some([r, g, b]);
                    }
                    ColorPickerTarget::GridColor => {
                        self.grid_options_draft.color = [r, g, b];
                    }
                    ColorPickerTarget::CanvasSizeBackground => {
                        self.canvas_size_modal.custom_rgb = [r, g, b];
                        self.canvas_size_modal.bg_choice = ResizeBackgroundChoice::Custom;
                    }
                    ColorPickerTarget::ImageSizePadBackground => {
                        self.image_size_modal.custom_rgb = [r, g, b];
                        self.image_size_modal.pad_choice = ResizeBackgroundChoice::Custom;
                    }
                    ColorPickerTarget::GradientStop(idx) => {
                        self.gradient_opts
                            .ensure_custom_stops(state.fg_color, state.bg_color);
                        if let Some(stop) = self.gradient_opts.stops.get_mut(idx) {
                            stop.color = [r, g, b];
                        }
                    }
                }
            }
        }
        if !self.color_picker_open {
            self.canvas_size_modal.picker_open = false;
            self.image_size_modal.picker_open = false;
        }

        if self.canvas_size_modal.open {
            self.render_canvas_size_modal(&ctx, &state, &mut semantics, &mut all_intents);
        }

        if self.image_size_modal.open {
            self.render_image_size_modal(&ctx, &state, &mut semantics, &mut all_intents);
        }

        if let Some(doc) = state.active_document() {
            if let Some(mut modal) = self.adjustment_modal.take() {
                if let Some(dropper) = modal.active_eyedropper {
                    let ptr_pos = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()));
                    let over_dialog = modal
                        .last_dialog_rect
                        .is_some_and(|r| ptr_pos.is_some_and(|p| r.contains(p)));
                    if !over_dialog && self.cursor_doc_px.is_some() {
                        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                    }
                    if !over_dialog
                        && ctx.input(|i| i.pointer.primary_clicked())
                        && let Some((cx, cy)) = self.cursor_doc_px
                    {
                        // Sample 3×3 average from original document pixels
                        let sx = (cx - 1).max(0);
                        let sy = (cy - 1).max(0);
                        let mut buf = [0u8; 3 * 3 * 4];
                        if let Ok(store) = self.doc_store.read()
                            && let Some(d) = store.get(doc.id)
                        {
                            d.composite_rect(sx, sy, 3, 3, &mut buf);
                        }
                        let mut sum = [0u32; 3];
                        let mut cnt = 0u32;
                        for px in buf.as_chunks::<4>().0 {
                            if px[3] > 0 {
                                sum[0] += u32::from(px[0]);
                                sum[1] += u32::from(px[1]);
                                sum[2] += u32::from(px[2]);
                                cnt += 1;
                            }
                        }
                        let rgb = [
                            sum[0].checked_div(cnt).unwrap_or(u32::from(buf[16])) as u8,
                            sum[1].checked_div(cnt).unwrap_or(u32::from(buf[17])) as u8,
                            sum[2].checked_div(cnt).unwrap_or(u32::from(buf[18])) as u8,
                        ];
                        apply_tone_eyedropper(&mut modal.spec, dropper, rgb);
                        if !ctx.input(|i| i.modifiers.shift) {
                            modal.active_eyedropper = None;
                        }
                    }
                }
                if render_adjustment_modal(&ctx, doc, &mut modal, &mut all_intents) {
                    self.adjustment_modal = Some(modal);
                }
            }
            if let Some(mut modal) = self.filter_modal.take()
                && render_filter_modal(&ctx, doc, &mut modal, &mut all_intents)
            {
                self.filter_modal = Some(modal);
            }
        } else {
            self.adjustment_modal = None;
            self.filter_modal = None;
        }

        if let Some(modal) = self.unsaved_confirm_modal.take() {
            let mut open = true;
            let is_quit = matches!(modal.action, PendingCloseAction::QuitApp);
            let discard_label = if is_quit && modal.remaining_dirty > 1 {
                "Discard All & Quit"
            } else {
                "Don't Save"
            };
            let footer = DialogFooterSpec::custom(
                vec![DialogFooterButton::new(
                    DialogAction::Extra(1),
                    discard_label,
                    ButtonVariant::Danger,
                )],
                vec![
                    DialogFooterButton::new(DialogAction::Ok, "Save", ButtonVariant::Primary),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let msg = if modal.remaining_dirty > 1 {
                format!(
                    "Save changes to '{}' before closing? ({} unsaved documents)",
                    modal.doc_title, modal.remaining_dirty
                )
            } else {
                format!("Save changes to '{}' before closing?", modal.doc_title)
            };
            let out = modal_dialog_with_footer(
                &ctx,
                "Unsaved Changes",
                420.0,
                &mut open,
                &footer,
                |ui| {
                    ui.label(msg);
                },
            );
            match out.as_ref().and_then(|o| o.action) {
                Some(DialogAction::Ok) => {
                    // Save this document first, then continue the pending close/quit once clean
                    self.pending_close_after_save = Some((modal.doc_id, modal.action));
                    if state.active_doc_id != Some(modal.doc_id) {
                        self.dispatch_cmd(EditorCommand::SelectDocument {
                            doc_id: modal.doc_id,
                        });
                    }
                    if let Some(doc) = state.documents.iter().find(|d| d.id == modal.doc_id) {
                        if let Some(save_path) = &doc.save_path {
                            self.pending_io_path = Some((save_path.clone(), false, None));
                            self.status_is_error = false;
                            self.status_notice = Some("Saving document…".to_owned());
                            self.dispatch_cmd(EditorCommand::SaveDocument { path: None });
                        } else {
                            self.open_save_as_dialog(&ctx, &state);
                        }
                    }
                }
                Some(DialogAction::Extra(1)) => match modal.action {
                    PendingCloseAction::QuitApp => {
                        self.close_sent = true;
                        let _ = self.quit_tx.send(true);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    PendingCloseAction::CloseDocs(mut ids) => {
                        self.dispatch_cmd(EditorCommand::CloseDocument {
                            doc_id: modal.doc_id,
                        });
                        ids.retain(|&id| id != modal.doc_id);
                        if !ids.is_empty() {
                            self.begin_close_action(
                                &ctx,
                                &state,
                                PendingCloseAction::CloseDocs(ids),
                            );
                        }
                    }
                },
                Some(DialogAction::Cancel) => {}
                None if open => {
                    self.unsaved_confirm_modal = Some(modal);
                }
                _ => {}
            }
        }

        if let Some(modal) = self.flatten_confirm_modal.take() {
            let mut open = true;
            let title = if modal.is_export {
                "Flatten Layers for Export?"
            } else {
                "Format Cannot Preserve Layers / Masks"
            };
            let confirm_label = if modal.is_export {
                "Flatten & Export"
            } else {
                "Flatten & Export Copy"
            };
            let footer = DialogFooterSpec::custom(
                Vec::new(),
                vec![
                    DialogFooterButton::new(
                        DialogAction::Ok,
                        confirm_label,
                        ButtonVariant::Primary,
                    ),
                    DialogFooterButton::new(
                        DialogAction::Extra(1),
                        "Save as .ora…",
                        ButtonVariant::Secondary,
                    ),
                    DialogFooterButton::new(
                        DialogAction::Cancel,
                        "Cancel",
                        ButtonVariant::Secondary,
                    ),
                ],
            );
            let out = modal_dialog_with_footer(&ctx, title, 450.0, &mut open, &footer, |ui| {
                ui.label(&modal.message);
            });
            match out.as_ref().and_then(|o| o.action) {
                Some(DialogAction::Ok) => {
                    self.pending_io_path = Some((modal.path.clone(), true, modal.quality));
                    self.status_is_error = false;
                    self.status_notice = Some("Exporting flattened image…".to_owned());
                    all_intents.push(EditorUiIntent::Command(EditorCommand::ExportDocument {
                        path: modal.path,
                        confirm_flatten: true,
                        quality: modal.quality,
                    }));
                }
                Some(DialogAction::Extra(1)) => {
                    all_intents.push(EditorUiIntent::SaveAsDialog);
                }
                Some(_) => {}
                None if open => {
                    self.flatten_confirm_modal = Some(modal);
                }
                None => {}
            }
        }

        if self.canvas_ctx_open && !self.has_modal_open() {
            let doc = state.active_document();
            let has_doc = doc.is_some();
            let active_layer = doc.and_then(|d| {
                d.active_layer_id
                    .and_then(|aid| d.layers.iter().find(|l| l.id == aid))
            });
            let has_raster =
                active_layer.is_some_and(|l| l.kind == LayerKind::Raster && l.pixel_tile_count > 0);
            let layer_unlocked = active_layer.is_some_and(|l| !l.locked);
            let has_cursor_pos = self.canvas_ctx_doc_px.is_some();
            let entries = [
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-paste",
                    label: "Paste",
                    shortcut: "Ctrl+V",
                    icon: Some(Icon::Paste),
                    enabled: true,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-paste-here",
                    label: "Paste Here",
                    shortcut: "",
                    icon: Some(Icon::Paste),
                    enabled: has_doc && has_cursor_pos,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-paste-new-doc",
                    label: "Paste as New Document",
                    shortcut: "",
                    icon: Some(Icon::NewFile),
                    enabled: true,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-copy",
                    label: "Copy Layer",
                    shortcut: "Ctrl+C",
                    icon: Some(Icon::Copy),
                    enabled: has_raster,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-copy-merged",
                    label: "Copy Merged",
                    shortcut: "Ctrl+Shift+C",
                    icon: Some(Icon::Duplicate),
                    enabled: has_doc,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-cut",
                    label: "Cut Layer",
                    shortcut: "Ctrl+X",
                    icon: Some(Icon::Crop),
                    enabled: has_raster && layer_unlocked,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-dup-layer",
                    label: "Duplicate Layer",
                    shortcut: "Ctrl+J",
                    icon: Some(Icon::Duplicate),
                    enabled: active_layer.is_some(),
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-new-layer",
                    label: "New Empty Layer",
                    shortcut: "Ctrl+Shift+N",
                    icon: Some(Icon::Plus),
                    enabled: has_doc,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-del-layer",
                    label: "Delete Layer",
                    shortcut: "",
                    icon: Some(Icon::Trash),
                    enabled: active_layer.is_some() && doc.is_some_and(|d| d.layers.len() > 1),
                    danger: true,
                    active: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-fit",
                    label: "Fit to View",
                    shortcut: "0",
                    icon: Some(Icon::FitView),
                    enabled: has_doc,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "cctx-actual",
                    label: "Actual Size 100%",
                    shortcut: "1",
                    icon: Some(Icon::ActualSize),
                    enabled: has_doc,
                    danger: false,
                    active: false,
                }),
            ];
            let mut owned_entries: Vec<OwnedPopupMenuEntry> =
                entries.into_iter().map(OwnedPopupMenuEntry::from).collect();
            let plugin_busy = self.plugin_bridge.is_busy();
            let plugin_ctx_ids: Vec<String> = {
                let catalog = self.plugin_bridge.ensure_discovered(false);
                let mut items = catalog.context_menus_for_target(
                    fw_protocol::plugin::PluginContextTarget::EditorCanvas,
                );
                for layer_item in catalog
                    .context_menus_for_target(fw_protocol::plugin::PluginContextTarget::EditorLayer)
                {
                    if !items
                        .iter()
                        .any(|existing| existing.unique_id == layer_item.unique_id)
                    {
                        items.push(layer_item);
                    }
                }
                let views: Vec<PluginContextMenuEntryView<'_>> = items
                    .iter()
                    .map(|it| PluginContextMenuEntryView {
                        id: it.unique_id.as_str(),
                        label: it.spec.label.as_str(),
                        shortcut: it.spec.shortcut.as_deref(),
                        icon: it.spec.icon.as_deref().and_then(Icon::from_token),
                        enabled: has_doc && active_layer.is_some() && !plugin_busy,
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

            if let Some(clicked) = owned_popup_menu_with_options(
                &ctx,
                "editor_canvas_context_menu",
                self.canvas_ctx_anchor,
                &owned_entries,
                &mut self.canvas_ctx_open,
                PopupMenuOptions::default(),
            )
            .clicked_id
            {
                if plugin_ctx_ids.iter().any(|pid| pid == &clicked) {
                    if let Some(doc) = doc {
                        match copy_active_layer_to_clipboard(
                            &self.doc_store,
                            &self.clipboard_slot,
                            doc.id,
                        ) {
                            Ok((payload, layer_name)) => {
                                match encode_png_rgba8(
                                    payload.width,
                                    payload.height,
                                    &payload.rgba8,
                                ) {
                                    Ok(png_bytes) => {
                                        let snap_path = std::env::temp_dir()
                                            .join(format!("photon-editor-plugin-{}.png", now_ms()));
                                        if let Err(err) =
                                            write_bytes_atomically(&png_bytes, &snap_path)
                                        {
                                            self.status_is_error = true;
                                            self.status_notice = Some(err.to_string());
                                        } else {
                                            let repaint_ctx = ctx.clone();
                                            let context = fw_protocol::plugin::PluginActionContext {
                                                document_meta: Some(
                                                    fw_protocol::plugin::PluginDocumentMeta {
                                                        document_id: Some(doc.id.0.to_string()),
                                                        title: Some(doc.title.clone()),
                                                        width: Some(doc.width),
                                                        height: Some(doc.height),
                                                        active_layer_name: Some(layer_name),
                                                        layer_count: Some(doc.layers.len()),
                                                        ..Default::default()
                                                    },
                                                ),
                                                snapshot: Some(
                                                    fw_protocol::plugin::RegionSnapshotDescriptor {
                                                        path: snap_path,
                                                        format: "png".to_owned(),
                                                        width: payload.width,
                                                        height: payload.height,
                                                        checksum: None,
                                                        source: None,
                                                    },
                                                ),
                                                ..Default::default()
                                            };
                                            match self.plugin_bridge.invoke_context_menu_action(
                                                &clicked,
                                                context,
                                                Arc::new(move || repaint_ctx.request_repaint()),
                                            ) {
                                                Ok(_) => {
                                                    self.status_is_error = false;
                                                    self.status_notice =
                                                        Some("Running plugin action…".to_owned());
                                                }
                                                Err(err) => {
                                                    self.status_is_error = true;
                                                    self.status_notice =
                                                        Some(format!("Plugin error: {err}"));
                                                }
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        self.status_is_error = true;
                                        self.status_notice = Some(err.to_string());
                                    }
                                }
                            }
                            Err(err) => {
                                self.status_is_error = true;
                                self.status_notice = Some(err);
                            }
                        }
                    }
                } else {
                    match clicked.as_str() {
                        "cctx-paste" => all_intents
                            .push(EditorUiIntent::PasteClipboardRequested { at_doc_pos: None }),
                        "cctx-paste-here" => {
                            all_intents.push(EditorUiIntent::PasteClipboardRequested {
                                at_doc_pos: self.canvas_ctx_doc_px,
                            })
                        }
                        "cctx-paste-new-doc" => {
                            all_intents.push(EditorUiIntent::NewDocumentFromClipboardRequested)
                        }
                        "cctx-copy" => all_intents.push(EditorUiIntent::CopyLayerRequested),
                        "cctx-copy-merged" => all_intents.push(EditorUiIntent::CopyMergedRequested),
                        "cctx-cut" => all_intents.push(EditorUiIntent::CutLayerRequested),
                        "cctx-dup-layer" => {
                            if let Some(l) = active_layer {
                                all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::DuplicateLayer { layer_id: l.id },
                                ));
                            }
                        }
                        "cctx-new-layer" => all_intents.push(EditorUiIntent::Command(
                            EditorCommand::AddEmptyLayer { name: None },
                        )),
                        "cctx-del-layer" => {
                            if let Some(l) = active_layer {
                                all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::DeleteLayer { layer_id: l.id },
                                ));
                            }
                        }
                        "cctx-fit" => all_intents.push(EditorUiIntent::ZoomFit),
                        "cctx-actual" => all_intents.push(EditorUiIntent::ZoomActualSize),
                        _ => {}
                    }
                }
            }
        }

        if self.layer_ctx_open
            && !self.has_modal_open()
            && let Some(target) = self.layer_ctx_target
            && let Some(doc) = state.active_document()
        {
            let mut owned_entries: Vec<OwnedPopupMenuEntry> = Vec::new();
            let mut plugin_ctx_ids: Vec<String> = Vec::new();
            let mut target_layer_name: Option<String> = None;

            match target {
                LayerContextTarget::Layer(lid) => {
                    if let Some(pos) = doc.layers.iter().position(|l| l.id == lid) {
                        let layer = &doc.layers[pos];
                        target_layer_name = Some(layer.name.clone());
                        let can_up = pos + 1 < doc.layers.len();
                        let can_down = pos > 0;
                        let has_sel = doc.selection.is_some();
                        let has_raster =
                            layer.kind == LayerKind::Raster && layer.pixel_tile_count > 0;

                        let add_mask_sub = [
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-mask-reveal-all",
                                label: "Reveal All",
                                shortcut: "",
                                icon: Some(Icon::Mask),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-mask-hide-all",
                                label: "Hide All",
                                shortcut: "",
                                icon: Some(Icon::Mask),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-mask-reveal-sel",
                                label: "Reveal Selection",
                                shortcut: "",
                                icon: Some(Icon::Mask),
                                enabled: has_sel,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-mask-hide-sel",
                                label: "Hide Selection",
                                shortcut: "",
                                icon: Some(Icon::Mask),
                                enabled: has_sel,
                                active: false,
                                danger: false,
                            }),
                        ];
                        let arrange_sub = [
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-arrange-front",
                                label: "Bring to Front",
                                shortcut: "Ctrl+Shift+]",
                                icon: Some(Icon::ArrowUp),
                                enabled: can_up,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-arrange-forward",
                                label: "Bring Forward",
                                shortcut: "Ctrl+]",
                                icon: Some(Icon::ArrowUp),
                                enabled: can_up,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-arrange-backward",
                                label: "Send Backward",
                                shortcut: "Ctrl+[",
                                icon: Some(Icon::ArrowDown),
                                enabled: can_down,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-arrange-back",
                                label: "Send to Back",
                                shortcut: "Ctrl+Shift+[",
                                icon: Some(Icon::ArrowDown),
                                enabled: can_down,
                                active: false,
                                danger: false,
                            }),
                        ];

                        let mut entries: Vec<PopupMenuEntry<'_>> = vec![
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-rename",
                                label: "Rename Layer…",
                                shortcut: "F2",
                                icon: Some(Icon::Edit),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-dup",
                                label: "Duplicate Layer",
                                shortcut: "Ctrl+J",
                                icon: Some(Icon::Duplicate),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-del",
                                label: "Delete Layer",
                                shortcut: "Del",
                                icon: Some(Icon::Trash),
                                enabled: doc.layers.len() > 1 && !layer.locked,
                                active: false,
                                danger: true,
                            }),
                            PopupMenuEntry::Separator,
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-clip",
                                label: if layer.clipped_to_below {
                                    "Release Clipping Mask"
                                } else {
                                    "Create Clipping Mask"
                                },
                                shortcut: "Ctrl+Alt+G",
                                icon: Some(Icon::Mask),
                                enabled: can_down || layer.clipped_to_below,
                                active: layer.clipped_to_below,
                                danger: false,
                            }),
                        ];
                        if layer.has_mask {
                            entries.push(PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-focus-mask",
                                label: "Focus Layer Mask",
                                shortcut: "",
                                icon: Some(Icon::Mask),
                                enabled: true,
                                active: false,
                                danger: false,
                            }));
                        } else {
                            entries.push(PopupMenuEntry::Submenu {
                                id: "lctx-add-mask-sub",
                                label: "Add Layer Mask",
                                icon: Some(Icon::Mask),
                                enabled: true,
                                items: &add_mask_sub,
                            });
                        }
                        entries.extend([
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-select-pixels",
                                label: "Select Pixels",
                                shortcut: "",
                                icon: Some(Icon::SelectRect),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Separator,
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-vis",
                                label: "Visible",
                                shortcut: "",
                                icon: Some(Icon::Eye),
                                enabled: true,
                                active: layer.visible,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-lock",
                                label: "Lock Layer",
                                shortcut: "Ctrl+/",
                                icon: Some(Icon::Lock),
                                enabled: true,
                                active: layer.locked,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-alpha-lock",
                                label: "Lock Transparent Pixels",
                                shortcut: "/",
                                icon: Some(Icon::Lock),
                                enabled: true,
                                active: layer.alpha_lock,
                                danger: false,
                            }),
                            PopupMenuEntry::Separator,
                            PopupMenuEntry::Submenu {
                                id: "lctx-arrange-sub",
                                label: "Arrange",
                                icon: Some(Icon::Layers),
                                enabled: can_up || can_down,
                                items: &arrange_sub,
                            },
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "lctx-fit-canvas",
                                label: "Fit Layer to Canvas",
                                shortcut: "",
                                icon: Some(Icon::FitView),
                                enabled: has_raster && !layer.locked,
                                active: false,
                                danger: false,
                            }),
                        ]);
                        owned_entries =
                            entries.into_iter().map(OwnedPopupMenuEntry::from).collect();

                        let plugin_busy = self.plugin_bridge.is_busy();
                        let catalog = self.plugin_bridge.ensure_discovered(false);
                        let items = catalog.context_menus_for_target(
                            fw_protocol::plugin::PluginContextTarget::EditorLayer,
                        );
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
                        if !sections.quick_actions.is_empty() || sections.plugins_submenu.is_some()
                        {
                            owned_entries.push(OwnedPopupMenuEntry::Separator);
                            owned_entries.extend(sections.quick_actions);
                            if let Some(sub) = sections.plugins_submenu {
                                owned_entries.push(sub);
                            }
                        }
                        plugin_ctx_ids = items.into_iter().map(|it| it.unique_id.clone()).collect();
                    }
                }
                LayerContextTarget::Mask(lid) => {
                    if let Some(layer) = doc.layers.iter().find(|l| l.id == lid && l.has_mask) {
                        let is_solo = self.mask_view == Some((doc.id, lid, MaskViewMode::Solo));
                        let is_rubylith =
                            self.mask_view == Some((doc.id, lid, MaskViewMode::Rubylith));
                        let entries = [
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-toggle-enable",
                                label: if layer.mask_enabled {
                                    "Disable Layer Mask"
                                } else {
                                    "Enable Layer Mask"
                                },
                                shortcut: "",
                                icon: Some(Icon::Eye),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-delete",
                                label: "Delete Layer Mask",
                                shortcut: "",
                                icon: Some(Icon::Trash),
                                enabled: true,
                                active: false,
                                danger: true,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-apply",
                                label: "Apply Layer Mask",
                                shortcut: "",
                                icon: Some(Icon::Check),
                                enabled: !layer.locked,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Separator,
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-toggle-link",
                                label: if layer.mask_linked {
                                    "Unlink Mask"
                                } else {
                                    "Link Mask"
                                },
                                shortcut: "",
                                icon: Some(Icon::Layers),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-invert",
                                label: "Invert Mask",
                                shortcut: "Ctrl+I",
                                icon: Some(Icon::SwapColors),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Separator,
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-sel-add",
                                label: "Add Mask to Selection",
                                shortcut: "",
                                icon: Some(Icon::SelectRect),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-sel-sub",
                                label: "Subtract Mask from Selection",
                                shortcut: "",
                                icon: Some(Icon::SelectRect),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-sel-int",
                                label: "Intersect Mask with Selection",
                                shortcut: "",
                                icon: Some(Icon::SelectRect),
                                enabled: true,
                                active: false,
                                danger: false,
                            }),
                            PopupMenuEntry::Separator,
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-view-solo",
                                label: "View Mask (Solo)",
                                shortcut: "",
                                icon: Some(Icon::Mask),
                                enabled: true,
                                active: is_solo,
                                danger: false,
                            }),
                            PopupMenuEntry::Item(PopupMenuItem {
                                id: "mctx-view-rubylith",
                                label: "Show Mask Overlay (Rubylith)",
                                shortcut: "\\",
                                icon: Some(Icon::Mask),
                                enabled: true,
                                active: is_rubylith,
                                danger: false,
                            }),
                        ];
                        owned_entries =
                            entries.into_iter().map(OwnedPopupMenuEntry::from).collect();
                    }
                }
                LayerContextTarget::Background => {
                    let cur_bg = doc.canvas_background;
                    let bg_vis = doc.canvas_background_visible;
                    let entries = [
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "bgctx-transparent",
                            label: "Transparent",
                            shortcut: "",
                            icon: Some(Icon::Grid),
                            enabled: true,
                            active: cur_bg.is_none(),
                            danger: false,
                        }),
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "bgctx-white",
                            label: "White",
                            shortcut: "",
                            icon: Some(Icon::Grid),
                            enabled: true,
                            active: cur_bg == Some([255, 255, 255]),
                            danger: false,
                        }),
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "bgctx-black",
                            label: "Black",
                            shortcut: "",
                            icon: Some(Icon::Grid),
                            enabled: true,
                            active: cur_bg == Some([0, 0, 0]),
                            danger: false,
                        }),
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "bgctx-custom",
                            label: "Custom Color…",
                            shortcut: "",
                            icon: Some(Icon::ColorTune),
                            enabled: true,
                            active: cur_bg.is_some_and(|c| c != [255, 255, 255] && c != [0, 0, 0]),
                            danger: false,
                        }),
                        PopupMenuEntry::Separator,
                        PopupMenuEntry::Item(PopupMenuItem {
                            id: "bgctx-visible",
                            label: "Show Canvas Background",
                            shortcut: "",
                            icon: Some(Icon::Eye),
                            enabled: cur_bg.is_some(),
                            active: cur_bg.is_some() && bg_vis,
                            danger: false,
                        }),
                    ];
                    owned_entries = entries.into_iter().map(OwnedPopupMenuEntry::from).collect();
                }
            }

            if owned_entries.is_empty() {
                self.layer_ctx_open = false;
            } else if let Some(clicked) = owned_popup_menu_with_options(
                &ctx,
                "editor_layer_context_menu",
                self.layer_ctx_anchor,
                &owned_entries,
                &mut self.layer_ctx_open,
                PopupMenuOptions {
                    trigger_rect: None,
                    trailing_check: true,
                    stay_open_ids: &[],
                },
            )
            .clicked_id
            {
                if plugin_ctx_ids.iter().any(|pid| pid == &clicked) {
                    match copy_active_layer_to_clipboard(
                        &self.doc_store,
                        &self.clipboard_slot,
                        doc.id,
                    ) {
                        Ok((payload, layer_name)) => {
                            match encode_png_rgba8(payload.width, payload.height, &payload.rgba8) {
                                Ok(png_bytes) => {
                                    let snap_path = std::env::temp_dir()
                                        .join(format!("photon-editor-plugin-{}.png", now_ms()));
                                    if let Err(err) = write_bytes_atomically(&png_bytes, &snap_path)
                                    {
                                        self.status_is_error = true;
                                        self.status_notice = Some(err.to_string());
                                    } else {
                                        let repaint_ctx = ctx.clone();
                                        let context = fw_protocol::plugin::PluginActionContext {
                                            document_meta: Some(
                                                fw_protocol::plugin::PluginDocumentMeta {
                                                    document_id: Some(doc.id.0.to_string()),
                                                    title: Some(doc.title.clone()),
                                                    width: Some(doc.width),
                                                    height: Some(doc.height),
                                                    active_layer_name: Some(
                                                        target_layer_name.unwrap_or(layer_name),
                                                    ),
                                                    layer_count: Some(doc.layers.len()),
                                                    ..Default::default()
                                                },
                                            ),
                                            snapshot: Some(
                                                fw_protocol::plugin::RegionSnapshotDescriptor {
                                                    path: snap_path,
                                                    format: "png".to_owned(),
                                                    width: payload.width,
                                                    height: payload.height,
                                                    checksum: None,
                                                    source: None,
                                                },
                                            ),
                                            ..Default::default()
                                        };
                                        match self.plugin_bridge.invoke_context_menu_action(
                                            &clicked,
                                            context,
                                            Arc::new(move || repaint_ctx.request_repaint()),
                                        ) {
                                            Ok(_) => {
                                                self.status_is_error = false;
                                                self.status_notice =
                                                    Some("Running plugin action…".to_owned());
                                            }
                                            Err(err) => {
                                                self.status_is_error = true;
                                                self.status_notice =
                                                    Some(format!("Plugin error: {err}"));
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    self.status_is_error = true;
                                    self.status_notice = Some(err.to_string());
                                }
                            }
                        }
                        Err(err) => {
                            self.status_is_error = true;
                            self.status_notice = Some(err);
                        }
                    }
                } else {
                    match target {
                        LayerContextTarget::Layer(lid) => {
                            let layer = doc.layers.iter().find(|l| l.id == lid);
                            let pos = doc.layers.iter().position(|l| l.id == lid);
                            match clicked.as_str() {
                                "lctx-rename" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::StartRenameLayer(
                                            lid,
                                            l.name.clone(),
                                        ));
                                    }
                                }
                                "lctx-dup" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::DuplicateLayer { layer_id: lid },
                                )),
                                "lctx-del" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::DeleteLayer { layer_id: lid },
                                )),
                                "lctx-clip" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerClipped {
                                                layer_id: lid,
                                                clipped: !l.clipped_to_below,
                                            },
                                        ));
                                    }
                                }
                                "lctx-focus-mask" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::SetLayerEditTarget {
                                        layer_id: lid,
                                        target: LayerEditTarget::Mask,
                                    },
                                )),
                                "lctx-mask-reveal-all" => all_intents.push(
                                    EditorUiIntent::Command(EditorCommand::AddLayerMask {
                                        layer_id: lid,
                                        mode: LayerMaskMode::RevealAll,
                                    }),
                                ),
                                "lctx-mask-hide-all" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::AddLayerMask {
                                        layer_id: lid,
                                        mode: LayerMaskMode::HideAll,
                                    },
                                )),
                                "lctx-mask-reveal-sel" => all_intents.push(
                                    EditorUiIntent::Command(EditorCommand::AddLayerMask {
                                        layer_id: lid,
                                        mode: LayerMaskMode::RevealSelection,
                                    }),
                                ),
                                "lctx-mask-hide-sel" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::AddLayerMask {
                                        layer_id: lid,
                                        mode: LayerMaskMode::HideSelection,
                                    },
                                )),
                                "lctx-select-pixels" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::LoadSelectionFromLayer {
                                        layer_id: lid,
                                        mode: SelectionMode::Replace,
                                    },
                                )),
                                "lctx-vis" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerVisibility {
                                                layer_id: lid,
                                                visible: !l.visible,
                                            },
                                        ));
                                    }
                                }
                                "lctx-lock" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerLocked {
                                                layer_id: lid,
                                                locked: !l.locked,
                                            },
                                        ));
                                    }
                                }
                                "lctx-alpha-lock" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerAlphaLock {
                                                layer_id: lid,
                                                alpha_lock: !l.alpha_lock,
                                            },
                                        ));
                                    }
                                }
                                "lctx-arrange-front" => {
                                    if doc.layers.len() > 1 {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::ReorderLayer {
                                                layer_id: lid,
                                                new_index: doc.layers.len() - 1,
                                            },
                                        ));
                                    }
                                }
                                "lctx-arrange-forward" => {
                                    if let Some(p) = pos
                                        && p + 1 < doc.layers.len()
                                    {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::ReorderLayer {
                                                layer_id: lid,
                                                new_index: p + 1,
                                            },
                                        ));
                                    }
                                }
                                "lctx-arrange-backward" => {
                                    if let Some(p) = pos
                                        && p > 0
                                    {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::ReorderLayer {
                                                layer_id: lid,
                                                new_index: p - 1,
                                            },
                                        ));
                                    }
                                }
                                "lctx-arrange-back" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::ReorderLayer {
                                        layer_id: lid,
                                        new_index: 0,
                                    },
                                )),
                                "lctx-fit-canvas" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::FitLayerToCanvas { layer_id: lid },
                                )),
                                _ => {}
                            }
                        }
                        LayerContextTarget::Mask(lid) => {
                            let layer = doc.layers.iter().find(|l| l.id == lid);
                            match clicked.as_str() {
                                "mctx-toggle-enable" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerMaskEnabled {
                                                layer_id: lid,
                                                enabled: !l.mask_enabled,
                                            },
                                        ));
                                    }
                                }
                                "mctx-delete" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::RemoveLayerMask { layer_id: lid },
                                )),
                                "mctx-apply" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::ApplyLayerMask { layer_id: lid },
                                )),
                                "mctx-toggle-link" => {
                                    if let Some(l) = layer {
                                        all_intents.push(EditorUiIntent::Command(
                                            EditorCommand::SetLayerMaskLinked {
                                                layer_id: lid,
                                                linked: !l.mask_linked,
                                            },
                                        ));
                                    }
                                }
                                "mctx-invert" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::InvertLayerMask { layer_id: lid },
                                )),
                                "mctx-sel-add" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::LoadSelectionFromMask {
                                        layer_id: lid,
                                        mode: SelectionMode::Add,
                                    },
                                )),
                                "mctx-sel-sub" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::LoadSelectionFromMask {
                                        layer_id: lid,
                                        mode: SelectionMode::Subtract,
                                    },
                                )),
                                "mctx-sel-int" => all_intents.push(EditorUiIntent::Command(
                                    EditorCommand::LoadSelectionFromMask {
                                        layer_id: lid,
                                        mode: SelectionMode::Intersect,
                                    },
                                )),
                                "mctx-view-solo" => {
                                    all_intents.push(EditorUiIntent::ToggleMaskViewMode {
                                        layer_id: lid,
                                        mode: MaskViewMode::Solo,
                                    });
                                }
                                "mctx-view-rubylith" => {
                                    all_intents.push(EditorUiIntent::ToggleMaskViewMode {
                                        layer_id: lid,
                                        mode: MaskViewMode::Rubylith,
                                    });
                                }
                                _ => {}
                            }
                        }
                        LayerContextTarget::Background => match clicked.as_str() {
                            "bgctx-transparent" => all_intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: None,
                                    visible: true,
                                },
                            )),
                            "bgctx-white" => all_intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: Some([255, 255, 255]),
                                    visible: true,
                                },
                            )),
                            "bgctx-black" => all_intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: Some([0, 0, 0]),
                                    visible: true,
                                },
                            )),
                            "bgctx-custom" => all_intents.push(EditorUiIntent::OpenColorPicker(
                                ColorPickerTarget::CanvasBackground,
                            )),
                            "bgctx-visible" => all_intents.push(EditorUiIntent::Command(
                                EditorCommand::SetCanvasBackground {
                                    color: doc.canvas_background,
                                    visible: !doc.canvas_background_visible,
                                },
                            )),
                            _ => {}
                        },
                    }
                }
            }
        }

        if self.open_file_dialog.is_open()
            || self.import_layer_dialog.is_open()
            || self.save_file_dialog.is_open()
            || self.export_file_dialog.is_open()
            || self.companion_app_dialog.is_open()
            || self.custom_font_dialog.is_open()
            || self.install_plugin_dialog.is_open()
        {
            render_modal_lock_scrim_with_rect(&ctx, "Waiting for file dialog…");
        }

        if drop_poll.hovering_count > 0 {
            paint_drop_overlay(ui, ctx.content_rect(), "Drop image, .ora, or .psd to open");
        }

        self.handle_intents(&ctx, frame, &state, all_intents);
        self.last_nodes = semantics.nodes().to_vec();
        self.process_pending_debug(&ctx, &state);

        if !self.first_frame_logged {
            self.first_frame_logged = true;
            let frame_ms = self.milestones.mark_gui_frame_ready();
            tracing::info!(
                target: "editor::perf",
                elapsed_ms = frame_ms,
                ppp = self.last_ppp,
                "gui_frame_ready"
            );
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config_now();
        self.persist_ui_state_if_enabled();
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

    let instance_name = if let Some(inst) = cli.instance.clone() {
        inst
    } else if cli.new_window {
        format!("win-{}", std::process::id())
    } else {
        if let Ok(true) = try_forward_open_to_default_instance(
            rt.handle(),
            cli.profile.as_deref(),
            cli.sandbox_dir.clone(),
            cli.target.as_deref(),
        ) {
            return ExitCode::SUCCESS;
        }
        "default".to_owned()
    };

    let (identity, paths) = match resolve_editor_identity(
        cli.profile.as_deref(),
        cli.sandbox_dir.clone(),
        Some(&instance_name),
    ) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("failed to resolve editor identity: {err}");
            return ExitCode::FAILURE;
        }
    };

    let cfg_path = resolve_editor_config_path(&paths, cli.config.as_deref());
    let pre_cfg = load_editor_config(&cfg_path);
    let ui_state_path = paths.config_dir.join("ui_state.json");
    let saved_ui = if pre_cfg.workspace.remember_ui_state {
        load_editor_ui_state(&ui_state_path)
    } else {
        None
    };

    let init_w = saved_ui
        .as_ref()
        .map(|s| f32::from(s.window_width))
        .unwrap_or(1360.0);
    let init_h = saved_ui
        .as_ref()
        .map(|s| f32::from(s.window_height))
        .unwrap_or(860.0);

    let egui_ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let repaint_slot = egui_ctx_slot.clone();
    let repaint_hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Ok(guard) = repaint_slot.lock()
            && let Some(ctx) = guard.as_ref()
        {
            ctx.request_repaint();
        }
    });

    let (debug_router, debug_rx) = DebugRouter::with_gui_channel(32, Some(repaint_hook.clone()));

    let focus_seq = Arc::new(AtomicU64::new(0));
    let focus_seq_hook = focus_seq.clone();
    let pending_activation_token: PendingActivationTokenSlot = Arc::new(Mutex::new(None));
    let token_slot_hook = pending_activation_token.clone();
    let focus_ctx_slot = egui_ctx_slot.clone();
    let focus_hook: WindowFocusHook = Arc::new(move |token| {
        if let Some(tok) = token.filter(|t| !t.trim().is_empty())
            && let Ok(mut guard) = token_slot_hook.lock()
        {
            *guard = Some(tok);
        }
        focus_seq_hook.fetch_add(1, Ordering::Release);
        if let Ok(guard) = focus_ctx_slot.lock()
            && let Some(ctx) = guard.as_ref()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    });

    let diag_slot: DiagnosticsSlot = Arc::new(Mutex::new(EditorDiagnostics::default()));

    let host = match StartedEditorHost::start_on(
        rt.handle(),
        HostLaunchConfig {
            profile: cli.profile.clone(),
            sandbox_dir: cli.sandbox_dir.clone(),
            instance: instance_name,
            mode: "gui".to_owned(),
            config_path: cli.config.clone(),
            initial_target: cli.target.clone(),
            create_default_doc: false,
            with_stderr_log: !cli.quiet_stderr,
            doc_store: new_shared_document_store(),
            clipboard_slot: new_shared_clipboard_slot(),
            diagnostics: diag_slot.clone(),
            repaint_hook: Some(repaint_hook.clone()),
            focus_hook: Some(focus_hook),
        },
        debug_router,
    ) {
        Ok(h) => h,
        Err(err) => {
            eprintln!("failed to start editor host: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut quit_wake_rx = host.quit_rx.clone();
    let quit_repaint = repaint_hook.clone();
    rt.spawn(async move {
        // IPC-driven shutdown arrives on a tokio task, not an egui event. Wake the
        // idle UI loop so `ViewportCommand::Close` is actually observed (X11 idle fix).
        let _ = quit_wake_rx.changed().await;
        quit_repaint();
    });

    let init_maximized = match host.config.workspace.startup_sizing {
        editor_protocol::StartupWindowMode::LastState => {
            saved_ui.as_ref().is_some_and(|s| s.window_maximized)
        }
        editor_protocol::StartupWindowMode::Maximize => true,
    };

    let native_opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(&identity.display_name)
            .with_app_id(&identity.app_id)
            .with_inner_size([init_w, init_h])
            .with_min_inner_size([
                f32::from(host.config.workspace.min_width_pt),
                f32::from(host.config.workspace.min_height_pt),
            ])
            .with_maximized(init_maximized),
        ..Default::default()
    };

    let rt_handle = rt.handle().clone();
    let core = host.core.clone();
    let doc_store = host.doc_store.clone();
    let clipboard_slot = host.clipboard_slot.clone();
    let state_rx = host.core.subscribe_state();
    let quit_rx = host.quit_rx.clone();
    let quit_tx = host.quit_tx.clone();
    let milestones = host.milestones.clone();
    let host_paths = host.paths.clone();
    let host_cfg_path = host.config_file_path.clone();
    let host_cfg = host.config.clone();

    let run_res = eframe::run_native(
        &identity.display_name,
        native_opts,
        Box::new(move |cc| {
            if let Ok(mut guard) = egui_ctx_slot.lock() {
                *guard = Some(cc.egui_ctx.clone());
            }

            let mut prefs = EditorUiPrefs::from_config(&host_cfg);
            if let Some(saved) = &saved_ui {
                prefs.apply_ui_state(saved);
            }

            let dpi_ctl = DpiController::detect_host();
            let mut font_mgr = FontManager::new(true);
            let policy = prefs.font_policy();
            let active_font = font_mgr.sync_policy(&cc.egui_ctx, dpi_ctl.probe().desktop, &policy);
            set_use_svg_icons(&cc.egui_ctx, prefs.use_svg_icons);
            apply_anti_aliasing(&cc.egui_ctx, prefs.anti_aliasing);

            let mut theme_ctl = ThemeController::default();
            theme_ctl.sync(
                &cc.egui_ctx,
                prefs.theme_mode,
                f32::from(prefs.font_scale_pct) / 100.0,
                &active_font.egui_family,
            );

            let canvas_pipeline = CanvasPipelineState::new(doc_store.clone(), &host_cfg);

            Ok(Box::new(EditorEguiApp {
                rt_handle,
                core,
                doc_store,
                clipboard_slot,
                clipboard: ClipboardService::new(),
                state_rx,
                quit_rx,
                quit_tx,
                debug_rx,
                milestones,
                paths: host_paths,
                config_file_path: host_cfg_path,
                ui_state_file_path: ui_state_path,
                config: host_cfg,
                prefs,
                dpi_ctl,
                font_mgr,
                active_font,
                theme_ctl,
                zoom: 1.0,
                pan: Vec2::ZERO,
                fit_requested: true,
                cursor_doc_px: None,
                canvas_pipeline,
                layer_thumbs: HashMap::new(),
                mask_thumbs: HashMap::new(),
                layer_drag_reorder: None,
                layer_item_drag_reorder: None,
                expanded_vector_layers: HashSet::new(),
                rename_vector_item: None,
                pending_object_selection: None,
                drag_mask_layer: None,
                mask_view: None,
                layer_ctx_open: false,
                layer_ctx_anchor: Pos2::ZERO,
                layer_ctx_target: None,
                opacity_gesture_id: None,
                move_drag: None,
                guide_drag: None,
                selection_drag: None,
                selection_opts: SelectionToolOptions::default(),
                paint_opts: PaintToolOptions::default(),
                brush_canvas: BrushCanvasState::default(),
                fill_opts: FillToolOptions::default(),
                gradient_opts: GradientToolOptions::default(),
                gradient_draft: None,
                liquify_opts: LiquifyToolOptions::default(),
                liquify_drag: None,
                crop_tool: CropToolState::default(),
                shape_opts: ShapeToolOptions::default(),
                pen_draft: PenDraftState::default(),
                text_opts: TextToolOptions::default(),
                align_opts: AlignToolOptions::default(),
                object_opts: ObjectSelectOptions::default(),
                adjustment_modal: None,
                filter_modal: None,
                last_filter_spec: None,
                filter_preview_cache: FilterPreviewCache::default(),
                transform_session: None,
                last_transform_mode: TransformMode::Free,
                last_transform: None,
                vector_canvas: VectorCanvasState::default(),
                opacity_digit_buf: None,
                next_gesture_seq: 0,
                open_file_dialog: PendingDialog::new(),
                import_layer_dialog: PendingDialog::new(),
                save_file_dialog: PendingDialog::new(),
                export_file_dialog: PendingDialog::new(),
                companion_app_dialog: PendingDialog::new(),
                custom_font_dialog: PendingDialog::new(),
                install_plugin_dialog: PendingDialog::new(),
                pending_companion_role: None,
                paste_options: None,
                pending_paste_meta: None,
                pending_paste_after_new_doc: None,
                pending_new_doc_bg: None,
                pending_url_fetch: None,
                canvas_ctx_open: false,
                canvas_ctx_anchor: Pos2::ZERO,
                canvas_ctx_doc_px: None,
                pending_io_path: None,
                flatten_confirm_modal: None,
                unsaved_confirm_modal: None,
                pending_close_after_save: None,
                doc_tabs_menu: DocTabsMenuState::default(),
                active_menu: None,
                menu_anchors: Vec::new(),
                overflow_open: false,
                overflow_anchor: None,
                appearance_anchor: None,
                open_flyout_group: None,
                last_tool_per_group: std::collections::HashMap::new(),
                flyout_anchor: None,
                dock_tab_menu: None,
                dock_add_menu: None,
                new_doc_modal_open: false,
                new_doc_title: String::new(),
                new_doc_width: 1920,
                new_doc_height: 1080,
                new_doc_bg: None,
                new_doc_paste_clipboard: false,
                new_doc_source_input: String::new(),
                new_doc_clipboard_dims: None,
                new_doc_clipboard_label: None,
                new_layer_modal_open: false,
                new_layer_name: String::new(),
                new_layer_blend: BlendMode::Normal,
                new_layer_opacity_pct: 100.0,
                new_layer_clipped: false,
                rename_layer_modal_open: false,
                rename_layer_id: None,
                rename_layer_input: String::new(),
                rename_layer_just_opened: false,
                rename_doc_modal_open: false,
                rename_doc_id: None,
                rename_doc_is_file: false,
                rename_doc_input: String::new(),
                rename_doc_just_opened: false,
                grid_options_modal_open: false,
                grid_options_draft: GridOptionsDraft::default(),
                new_guide_modal_open: false,
                new_guide_orientation: GuideOrientation::Horizontal,
                new_guide_unit_percent: true,
                new_guide_position_input: "50".to_owned(),
                feather_modal_open: false,
                fill_sel_modal_open: false,
                fill_sel_source: 0,
                fill_sel_custom_rgb: [255, 255, 255],
                fill_sel_opacity_pct: 100.0,
                stroke_sel_modal_open: false,
                stroke_sel_width_px: 2.0,
                stroke_sel_position: editor_protocol::SelectionStrokePosition::Center,
                stroke_sel_source: 0,
                stroke_sel_custom_rgb: [0, 0, 0],
                stroke_sel_opacity_pct: 100.0,
                feather_radius_input: "5".to_owned(),
                expand_modal_open: false,
                expand_radius_input: "5".to_owned(),
                contract_modal_open: false,
                contract_radius_input: "5".to_owned(),
                save_sel_modal_open: false,
                save_sel_name: "Selection 1".to_owned(),
                save_sel_overwrite_id: None,
                save_sel_mode: editor_protocol::SelectionMode::Replace,
                load_sel_modal_open: false,
                load_sel_saved_id: None,
                load_sel_mode: editor_protocol::SelectionMode::Replace,
                load_sel_invert: false,
                canvas_size_modal: CanvasSizeModalState::default(),
                image_size_modal: ImageSizeModalState::default(),
                ctrl_v_handled_on_press: false,
                color_picker_open: false,
                color_picker_target: ColorPickerTarget::Foreground,
                color_picker_rgb: [255, 255, 255],
                quick_color: components::quick_color::QuickColorPopoverState::default(),
                status_notice: None,
                status_is_error: false,
                last_seen_state_rev: 0,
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
                last_window_width: init_w as u16,
                last_window_height: init_h as u16,
                last_window_maximized: init_maximized,
                focus_seq,
                handled_focus_seq: 0,
                pending_activation_token,
                focus_helper: WindowFocusHelper::new(),
                plugin_bridge: fw_shell::plugin::AppPluginBridge::new(
                    fw_protocol::plugin::PluginTargetApp::Editor,
                    fw_storage::Profile::resolve(None, None, "PHOTON_EDITOR")
                        .ok()
                        .and_then(|p| matches!(p, fw_storage::Profile::Dev).then_some("dev"))
                        .map(str::to_owned),
                    vec![
                        fw_protocol::plugin::CAP_FILE_PATH.to_owned(),
                        fw_protocol::plugin::CAP_DOCUMENT_META.to_owned(),
                        fw_protocol::plugin::CAP_REGION_SNAPSHOT.to_owned(),
                        fw_protocol::plugin::CAP_IMPORT_LAYER.to_owned(),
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
                diag_slot,
            }))
        }),
    );

    rt.block_on(host.shutdown());

    match run_res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("editor gui exited with error: {err}");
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

fn editor_profile_is_dev() -> bool {
    std::env::var("PHOTON_EDITOR_PROFILE")
        .map(|p| p.eq_ignore_ascii_case("dev"))
        .unwrap_or(false)
}

fn launch_editor_companion_viewer(
    spec: &fw_protocol::CompanionAppSpec,
    target: Option<&Path>,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let dev = editor_profile_is_dev();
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
        target,
        activation_token,
    )
}

fn launch_editor_companion_manager(
    spec: &fw_protocol::CompanionAppSpec,
    target: Option<&Path>,
    activation_token: Option<&str>,
) -> Result<(), String> {
    let dev = editor_profile_is_dev();
    let candidates: [&str; 2] = if dev {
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
            sibling_profile_env: dev.then_some(("PHOTON_MANAGER_PROFILE", "dev")),
            sibling_file_prefix_arg: Some("--reveal"),
            system_reveal_parent: true,
        },
        target,
        activation_token,
    )
}
