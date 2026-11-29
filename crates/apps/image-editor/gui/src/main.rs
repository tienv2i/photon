//! Standalone GUI host (`photon-image-editor`) built directly on `eframe` 0.37 (`Glow`),
//! `comp-egui-kit`, `comp-egui-viewport`, and `editor-core` / `editor-host`.

mod components;
mod compositor_worker;
mod ui_prefs;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::Parser;
use comp_egui_kit::{
    ActiveFontInfo, ButtonVariant, DesignTokens, DialogAction, DialogFooterButton,
    DialogFooterSpec, DpiController, FileFilterSpec, FontChoice, FontManager, FontSourcePolicy,
    PendingDialog, ScaleState, ThemeController, apply_anti_aliasing, color_picker_dialog,
    modal_dialog_with_footer, paint_drop_overlay, paint_modal_lock_scrim, poll_file_drop,
    set_use_svg_icons, setting_dimensions_row, setting_row,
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
    DiagnosticsSlot, SharedDocumentStore, WindowFocusHook, new_shared_document_store,
};
use editor_host::{
    HostLaunchConfig, StartedEditorHost, load_editor_config, resolve_editor_config_path,
    resolve_editor_identity, save_editor_config, try_forward_open_to_default_instance,
};
use editor_protocol::{
    EditorCommand, EditorConfig, EditorDiagnostics, EditorState, EditorTool, LayerId,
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
    CanvasPipelineState, MoveLayerDragState, parse_hex_rgb, render_canvas_stage,
};
use components::doc_tabs::render_doc_tabs;
use components::right_panels::{LayerThumbTextureMap, LayersPanelUiState, render_right_panels};
use components::settings_dialog::render_editor_settings_dialog;
use components::status_bar::render_status_bar;
use components::tool_rail::render_tool_rail;
use components::top_bar::render_top_bar;
use components::{ColorPickerTarget, EditorMenuKind, EditorUiIntent};
use ui_prefs::{EditorUiPrefs, load_editor_ui_state, save_editor_ui_state};

const MAX_SCREENSHOT_ARTIFACT_BYTES: usize = 32 * 1024 * 1024;
/// Outer width of the left tool rail panel: 36pt content + 2×5pt frame margin + 2×1pt stroke.
const RAIL_PANEL_WIDTH: f32 = 48.0;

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
    about = "Standalone Photon Image Editor GUI built on Photon Framework"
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

struct EditorEguiApp {
    rt_handle: tokio::runtime::Handle,
    core: CoreHandle<editor_core::EditorCore>,
    doc_store: SharedDocumentStore,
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
    layer_drag_reorder: Option<LayerId>,
    opacity_gesture_id: Option<String>,
    move_drag: Option<MoveLayerDragState>,
    next_gesture_seq: u64,
    open_file_dialog: PendingDialog<Vec<PathBuf>>,
    import_layer_dialog: PendingDialog<Vec<PathBuf>>,
    save_file_dialog: PendingDialog<Option<PathBuf>>,
    export_file_dialog: PendingDialog<Option<PathBuf>>,
    pending_io_path: Option<(String, bool, Option<u8>)>,
    flatten_confirm_modal: Option<PendingFlattenModal>,
    active_menu: Option<EditorMenuKind>,
    menu_anchors: Vec<(EditorMenuKind, Pos2, Rect)>,
    overflow_open: bool,
    overflow_anchor: Option<(Pos2, Rect)>,
    appearance_anchor: Option<(Pos2, Rect)>,
    open_flyout_group: Option<&'static str>,
    flyout_anchor: Option<(Pos2, Rect)>,
    new_doc_modal_open: bool,
    new_doc_title: String,
    new_doc_width: u32,
    new_doc_height: u32,
    rename_layer_modal_open: bool,
    rename_layer_id: Option<LayerId>,
    rename_layer_input: String,
    color_picker_open: bool,
    color_picker_target: ColorPickerTarget,
    color_picker_rgb: [u8; 3],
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
    focus_seq: Arc<AtomicU64>,
    handled_focus_seq: u64,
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

    fn save_config_now(&mut self) {
        self.prefs.sync_to_config(&mut self.config);
        let _ = save_editor_config(&self.config, &self.config_file_path);
    }

    fn build_font_policy(&self) -> FontSourcePolicy {
        match self.prefs.font_choice {
            FontChoice::BuiltinNoto => FontSourcePolicy::BuiltinNotoOnly,
            other => {
                if self.prefs.custom_font_path.trim().is_empty() {
                    FontSourcePolicy::SystemCatalog { choice: other }
                } else {
                    FontSourcePolicy::CustomFontFiles {
                        proportional_path: Some(PathBuf::from(self.prefs.custom_font_path.trim())),
                        monospace_path: None,
                    }
                }
            }
        }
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

    fn handle_intents(
        &mut self,
        ctx: &egui::Context,
        state: &EditorState,
        intents: Vec<EditorUiIntent>,
    ) {
        for intent in intents {
            match intent {
                EditorUiIntent::Command(cmd) => self.dispatch_cmd(cmd),
                EditorUiIntent::OpenNewDocModal => {
                    self.new_doc_title.clear();
                    self.new_doc_width = self.config.workspace.default_doc_width.clamp(16, 16_384);
                    self.new_doc_height =
                        self.config.workspace.default_doc_height.clamp(16, 16_384);
                    self.new_doc_modal_open = true;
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
                EditorUiIntent::OpenColorPicker(target) => {
                    self.color_picker_target = target;
                    self.color_picker_rgb = match target {
                        ColorPickerTarget::Foreground => {
                            [state.fg_color[0], state.fg_color[1], state.fg_color[2]]
                        }
                        ColorPickerTarget::Background => {
                            [state.bg_color[0], state.bg_color[1], state.bg_color[2]]
                        }
                        ColorPickerTarget::CanvasBgCustom => {
                            parse_hex_rgb(&self.config.appearance.canvas_bg_custom)
                                .unwrap_or([32, 32, 36])
                        }
                    };
                    self.color_picker_open = true;
                }
                EditorUiIntent::StartRenameLayer(id, cur_name) => {
                    self.rename_layer_id = Some(id);
                    self.rename_layer_input = cur_name;
                    self.rename_layer_modal_open = true;
                }
                EditorUiIntent::QuitApp => {
                    self.close_sent = true;
                    let _ = self.quit_tx.send(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                EditorUiIntent::Notice(msg) => {
                    self.status_is_error = false;
                    self.status_notice = Some(msg);
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, state: &EditorState) {
        if ctx.egui_wants_keyboard_input() || self.has_modal_open() {
            return;
        }
        let mut intents = Vec::new();
        ctx.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            let shift = i.modifiers.shift;
            if ctrl && shift && i.key_pressed(Key::N) {
                intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                    name: None,
                }));
            } else if ctrl && i.key_pressed(Key::N) {
                intents.push(EditorUiIntent::OpenNewDocModal);
            } else if ctrl && i.key_pressed(Key::O) {
                intents.push(EditorUiIntent::OpenFileDialog);
            } else if ctrl && shift && i.key_pressed(Key::S) {
                intents.push(EditorUiIntent::SaveAsDialog);
            } else if ctrl && i.key_pressed(Key::S) {
                intents.push(EditorUiIntent::SaveDialog);
            } else if ctrl && shift && i.key_pressed(Key::E) {
                intents.push(EditorUiIntent::ExportDialog);
            } else if (ctrl && shift && i.key_pressed(Key::Z)) || (ctrl && i.key_pressed(Key::Y)) {
                intents.push(EditorUiIntent::Command(EditorCommand::Redo));
            } else if ctrl && i.key_pressed(Key::Z) {
                intents.push(EditorUiIntent::Command(EditorCommand::Undo));
            } else if ctrl && i.key_pressed(Key::J) {
                if let Some(doc) = state.active_document()
                    && let Some(layer_id) = doc.active_layer_id
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::DuplicateLayer {
                        layer_id,
                    }));
                }
            } else if ctrl && i.key_pressed(Key::Comma) {
                intents.push(EditorUiIntent::OpenSettingsDialog);
            } else if ctrl && i.key_pressed(Key::R) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleRulers));
            } else if ctrl && i.key_pressed(Key::Semicolon) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides));
            } else if ctrl && i.key_pressed(Key::Quote) {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleGrid));
            } else if ctrl && i.key_pressed(Key::Q) {
                intents.push(EditorUiIntent::QuitApp);
            } else if !ctrl && i.key_pressed(Key::V) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Move,
                }));
            } else if !ctrl && i.key_pressed(Key::H) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Hand,
                }));
            } else if !ctrl && i.key_pressed(Key::Z) {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Zoom,
                }));
            } else if !ctrl && i.key_pressed(Key::X) {
                intents.push(EditorUiIntent::Command(EditorCommand::SwapColors));
            } else if !ctrl && i.key_pressed(Key::D) {
                intents.push(EditorUiIntent::Command(EditorCommand::ResetColors));
            } else if !ctrl && i.key_pressed(Key::Num0) {
                intents.push(EditorUiIntent::ZoomFit);
            } else if !ctrl && i.key_pressed(Key::Num1) {
                intents.push(EditorUiIntent::ZoomActualSize);
            } else if !ctrl && i.key_pressed(Key::Plus) {
                intents.push(EditorUiIntent::ZoomIn);
            } else if !ctrl && i.key_pressed(Key::Minus) {
                intents.push(EditorUiIntent::ZoomOut);
            } else if i.key_pressed(Key::F11) {
                intents.push(EditorUiIntent::ToggleFullscreen);
            }
        });
        self.handle_intents(ctx, state, intents);
    }

    fn has_modal_open(&self) -> bool {
        self.prefs.show_settings_dialog
            || self.new_doc_modal_open
            || self.rename_layer_modal_open
            || self.color_picker_open
            || self.flatten_confirm_modal.is_some()
            || self.open_file_dialog.is_open()
            || self.import_layer_dialog.is_open()
            || self.save_file_dialog.is_open()
            || self.export_file_dialog.is_open()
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

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_id += 1;

        if *self.quit_rx.borrow() && !self.close_sent {
            self.close_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let cur_focus = self.focus_seq.load(Ordering::Relaxed);
        if cur_focus != self.handled_focus_seq {
            self.handled_focus_seq = cur_focus;
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        let win_rect = ctx.content_rect();
        if win_rect.width() > 200.0 && win_rect.height() > 200.0 {
            self.last_window_width = win_rect.width().round() as u16;
            self.last_window_height = win_rect.height().round() as u16;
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
        if state.revision != self.last_seen_state_rev {
            self.last_seen_state_rev = state.revision;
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

        self.handle_shortcuts(&ctx, &state);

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
                    &mut semantics,
                );
                all_intents.extend(intents);
                if changed {
                    prefs_changed = true;
                }
                let tab_intents = render_doc_tabs(ui, &state, &mut semantics);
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
            .exact_size(RAIL_PANEL_WIDTH)
            .show(ui, |ui| {
                let rail_intents = render_tool_rail(
                    &ctx,
                    ui,
                    &state,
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
                drag_reorder_layer: &mut self.layer_drag_reorder,
                opacity_gesture_id: &mut self.opacity_gesture_id,
                next_gesture_seq: &mut self.next_gesture_seq,
            };
            render_right_panels(
                ui,
                &state,
                &mut self.prefs,
                &mut layers_ui,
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
                    &mut self.next_gesture_seq,
                    &mut semantics,
                );
                self.cursor_doc_px = stage_out.cursor_doc_px;
                all_intents.extend(stage_out.intents);
            });

        let settings_out =
            render_editor_settings_dialog(&ctx, &mut self.prefs, &mut self.config, &mut semantics);
        if settings_out.config_changed || prefs_changed {
            self.apply_config_if_dirty(&ctx);
        }
        if settings_out.open_canvas_bg_picker {
            all_intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::CanvasBgCustom,
            ));
        }

        if self.new_doc_modal_open {
            let mut open = true;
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
                modal_dialog_with_footer(&ctx, "New Document", 360.0, &mut open, &footer, |ui| {
                    setting_row(ui, "Title", |ui, w| {
                        ui.add_sized(
                            Vec2::new(w, DesignTokens::CONTROL_HEIGHT),
                            TextEdit::singleline(&mut self.new_doc_title).hint_text("Untitled"),
                        );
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
                });
            match out.as_ref().and_then(|o| o.action) {
                Some(DialogAction::RestoreDefault) => {
                    self.new_doc_title.clear();
                    self.new_doc_width = self.config.workspace.default_doc_width;
                    self.new_doc_height = self.config.workspace.default_doc_height;
                }
                Some(DialogAction::Ok) => {
                    let title = if self.new_doc_title.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_doc_title.trim().to_owned())
                    };
                    all_intents.push(EditorUiIntent::Command(EditorCommand::NewDocument {
                        title,
                        width: self.new_doc_width,
                        height: self.new_doc_height,
                    }));
                    self.fit_requested = true;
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

        if self.rename_layer_modal_open {
            let mut open = true;
            let mut enter_confirm = false;
            let footer = DialogFooterSpec::ok_cancel("Rename", "Cancel");
            let out =
                modal_dialog_with_footer(&ctx, "Rename Layer", 320.0, &mut open, &footer, |ui| {
                    let ed = ui.add(
                        TextEdit::singleline(&mut self.rename_layer_input)
                            .desired_width(f32::INFINITY),
                    );
                    if ed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        enter_confirm = true;
                    }
                });
            let act = out.as_ref().and_then(|o| o.action);
            if (enter_confirm || act == Some(DialogAction::Ok))
                && let Some(layer_id) = self.rename_layer_id
                && !self.rename_layer_input.trim().is_empty()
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
                    ColorPickerTarget::CanvasBgCustom => {
                        self.config.appearance.canvas_bg_custom = format!("#{r:02X}{g:02X}{b:02X}");
                        self.save_config_now();
                    }
                }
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

        if self.open_file_dialog.is_open()
            || self.import_layer_dialog.is_open()
            || self.save_file_dialog.is_open()
            || self.export_file_dialog.is_open()
        {
            paint_modal_lock_scrim(&ctx, "Waiting for file dialog…");
        }

        if drop_poll.hovering_count > 0 {
            paint_drop_overlay(ui, ctx.content_rect(), "Drop image, .ora, or .psd to open");
        }

        self.handle_intents(&ctx, &state, all_intents);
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
    let focus_ctx_slot = egui_ctx_slot.clone();
    let focus_hook: WindowFocusHook = Arc::new(move |_token| {
        focus_seq_hook.fetch_add(1, Ordering::Relaxed);
        if let Ok(guard) = focus_ctx_slot.lock()
            && let Some(ctx) = guard.as_ref()
        {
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
            create_default_doc: !cli.no_default_doc,
            with_stderr_log: !cli.quiet_stderr,
            doc_store: new_shared_document_store(),
            diagnostics: diag_slot.clone(),
            repaint_hook: Some(repaint_hook),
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

    let native_opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(&identity.display_name)
            .with_app_id(&identity.app_id)
            .with_inner_size([init_w, init_h])
            .with_min_inner_size([
                f32::from(host.config.workspace.min_width_pt),
                f32::from(host.config.workspace.min_height_pt),
            ]),
        ..Default::default()
    };

    let rt_handle = rt.handle().clone();
    let core = host.core.clone();
    let doc_store = host.doc_store.clone();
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
            let policy = match prefs.font_choice {
                FontChoice::BuiltinNoto => FontSourcePolicy::BuiltinNotoOnly,
                other => {
                    if prefs.custom_font_path.trim().is_empty() {
                        FontSourcePolicy::SystemCatalog { choice: other }
                    } else {
                        FontSourcePolicy::CustomFontFiles {
                            proportional_path: Some(PathBuf::from(prefs.custom_font_path.trim())),
                            monospace_path: None,
                        }
                    }
                }
            };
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
                layer_drag_reorder: None,
                opacity_gesture_id: None,
                move_drag: None,
                next_gesture_seq: 0,
                open_file_dialog: PendingDialog::new(),
                import_layer_dialog: PendingDialog::new(),
                save_file_dialog: PendingDialog::new(),
                export_file_dialog: PendingDialog::new(),
                pending_io_path: None,
                flatten_confirm_modal: None,
                active_menu: None,
                menu_anchors: Vec::new(),
                overflow_open: false,
                overflow_anchor: None,
                appearance_anchor: None,
                open_flyout_group: None,
                flyout_anchor: None,
                new_doc_modal_open: false,
                new_doc_title: String::new(),
                new_doc_width: 1920,
                new_doc_height: 1080,
                rename_layer_modal_open: false,
                rename_layer_id: None,
                rename_layer_input: String::new(),
                color_picker_open: false,
                color_picker_target: ColorPickerTarget::Foreground,
                color_picker_rgb: [255, 255, 255],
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
                focus_seq,
                handled_focus_seq: 0,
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
