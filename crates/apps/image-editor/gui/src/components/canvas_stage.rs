//! Central Canvas stage (`Milestone 9D`):
//! - Strict separation of Input Routing (`handle_canvas_input`) and Presentation (`paint_canvas_stage`)
//! - Incremental CPU Compositor (`CompositorWorker`) -> Mutable GPU `TiledViewportPool` (`512×512`)
//! - Zero alpha double-compositing (detailed tile replaces overview sub-rect, never blends over it)
//! - `Nearest` magnification at `>= 4.0x` physical pixel zoom, `Linear` below `4.0x`
//! - Bounded `<= 4` GPU tile uploads per frame, zero idle repaints when stationary
//! - Crisp overlays (`egui::Painter`: Grid, Guides, Rulers, Active Layer Bounds) never filtered by image AA.

use std::collections::{HashSet, VecDeque};
use std::time::Instant;

use comp_egui_kit::size_binding::SizeField;
use comp_egui_kit::{
    DesignTokens, EmptyStateSpec, Icon, active_palette, empty_state, paint_alpha_checkerboard,
};
use comp_egui_viewport::{
    MutableTiledPaintCtx, SemanticCollector, TiledViewportPool, VIEWPORT_TILE_SIZE_PX,
    ViewportTransform, compute_scroll_zoom_factor, compute_viewport_transform_dpi,
    raw_wheel_scroll_y, tile_texture_options_for_scale,
};
use comp_image::{EditResample, resize_rgba8_buffer};
use editor_core::{
    CompiledTransform, DiagnosticsSlot, SharedDocumentStore, append_live_brush_points,
    begin_live_brush_stroke, build_level_dims, cancel_live_brush_stroke, commit_live_brush_stroke,
    dirty_tiles_canvas_rect, fetch_layer_mask_preview, render_document_preview_rgba,
    sample_document_color, snap_magnetic_segment,
};
use editor_protocol::{
    BrushKind, BrushStrokeParams, CanvasBackgroundMode, DocumentId, DocumentSummary, EditorCommand,
    EditorConfig, EditorResample, EditorState, EditorTool, GridStyle, GuideOrientation,
    LayerEditTarget, LayerId, SelectionMode, TransformTargetKind,
};
use egui::{
    Align2, Color32, CursorIcon, FontId, Key, PointerButton, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};

use super::vector_transform_overlay::{
    VectorCanvasState, handle_vector_and_transform_input, paint_vector_and_transform_overlays,
};
use super::{
    BrushToolOptions, CanvasResizePreview, ColorPickerTarget, CropDragSession, CropHandle,
    CropToolState, EditorUiIntent, FillToolOptions, GradientDraftState, GradientDragHandle,
    GradientToolOptions, LiquifyDragState, LiquifyToolOptions, MaskViewMode, PaintToolOptions,
    PenDraftState, SelectionToolOptions, ShapeToolOptions, TextToolOptions, TransformSession,
    push_semantic,
};
use crate::compositor_worker::{
    CompletedCanvasWork, CompositorWorker, OverviewJob, OverviewJobKind, TileJob,
};

const RULER_THICKNESS: f32 = 20.0;
const GUIDE_HIT_RADIUS_PT: f32 = 6.0;
const FRAME_TIME_HISTORY_CAP: usize = 120;
const MAX_TILE_UPLOADS_PER_FRAME_BURST: usize = 12;
const MAX_TILE_UPLOAD_BUDGET_MS: f64 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapKind {
    Guide,
    Grid,
    CanvasEdge,
    CanvasCenter,
    LayerEdge,
    LayerCenter,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveSnapLine {
    pub orientation: GuideOrientation,
    pub position_px: f32,
    pub kind: SnapKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveDistanceGuide {
    pub start_px: [f32; 2],
    pub end_px: [f32; 2],
    pub distance_px: u32,
}

#[derive(Debug, Clone)]
pub struct MoveLayerDragState {
    pub layer_id: LayerId,
    pub start_offset_x: i32,
    pub start_offset_y: i32,
    pub base_bounds_px: Option<[i32; 4]>,
    pub accum_dx: f32,
    pub accum_dy: f32,
    pub last_sent_x: i32,
    pub last_sent_y: i32,
    pub gesture_id: String,
    pub active_snaps: Vec<ActiveSnapLine>,
    /// `true` when Move Tool is dragging pixels inside the active selection (`MoveSelectedPixels`).
    pub moving_selection: bool,
    /// `true` when Move Tool is dragging an unlinked layer mask (`MoveLayerMask`).
    pub moving_mask: bool,
}

#[derive(Debug, Clone)]
pub struct GuideDragState {
    /// `None` when dragging a brand-new guide out from a ruler; `Some(id)` when moving an existing guide.
    pub guide_id: Option<u64>,
    pub orientation: GuideOrientation,
    pub position_px: f32,
    pub inside_canvas: bool,
    pub active_snap: Option<ActiveSnapLine>,
}

#[derive(Debug, Clone)]
pub enum SelectionDragState {
    Create {
        tool: EditorTool,
        anchor_px: Vec2,
        current_px: Vec2,
        effective_mode: SelectionMode,
        feather_px: f32,
        anti_alias: bool,
        space_last_px: Option<Vec2>,
    },
    MoveSelection {
        start_px: Vec2,
        dx: i32,
        dy: i32,
    },
    /// Holds the visual offset for the 1 frame between mouse release and `OffsetSelection`
    /// landing in `EditorCore`, eliminating any snap-back flicker to the old position.
    PendingMoveCommit {
        dx: i32,
        dy: i32,
        base_revision: u64,
    },
    Lasso {
        points: Vec<[f32; 2]>,
        effective_mode: SelectionMode,
        feather_px: f32,
        anti_alias: bool,
    },
    PolyLasso {
        points: Vec<[f32; 2]>,
        cursor_px: [f32; 2],
        effective_mode: SelectionMode,
        feather_px: f32,
        anti_alias: bool,
        last_click_time: f64,
    },
    MagneticLasso {
        anchors: Vec<[f32; 2]>,
        committed_segments: Vec<Vec<[f32; 2]>>,
        preview_segment: Vec<[f32; 2]>,
        cursor_px: [f32; 2],
        effective_mode: SelectionMode,
        feather_px: f32,
        anti_alias: bool,
        last_click_time: f64,
        last_snap_cursor: [f32; 2],
    },
}

#[inline]
fn img_to_screen(tf: ViewportTransform, pt: [f32; 2]) -> Pos2 {
    Pos2::new(
        tf.image_rect.left() + pt[0] * tf.effective_scale,
        tf.image_rect.top() + pt[1] * tf.effective_scale,
    )
}

fn snap_angle_45(origin: [f32; 2], target: [f32; 2]) -> [f32; 2] {
    let dx = target[0] - origin[0];
    let dy = target[1] - origin[1];
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-3 {
        return target;
    }
    let angle = dy.atan2(dx);
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (angle / step).round() * step;
    [
        origin[0] + len * snapped.cos(),
        origin[1] + len * snapped.sin(),
    ]
}

fn polyline_length(pts: &[[f32; 2]]) -> f32 {
    pts.windows(2)
        .map(|w| {
            let dx = w[1][0] - w[0][0];
            let dy = w[1][1] - w[0][1];
            (dx * dx + dy * dy).sqrt()
        })
        .sum()
}

fn flatten_magnetic_polygon(
    committed_segments: &[Vec<[f32; 2]>],
    closing_segment: &[[f32; 2]],
) -> Vec<[f32; 2]> {
    let mut pts: Vec<[f32; 2]> = Vec::new();
    for seg in committed_segments {
        for &p in seg {
            if pts
                .last()
                .is_none_or(|&last| (last[0] - p[0]).abs() > 0.25 || (last[1] - p[1]).abs() > 0.25)
            {
                pts.push(p);
            }
        }
    }
    for &p in closing_segment {
        if pts
            .last()
            .is_none_or(|&last| (last[0] - p[0]).abs() > 0.25 || (last[1] - p[1]).abs() > 0.25)
        {
            pts.push(p);
        }
    }
    pts
}

impl SelectionDragState {
    pub fn preview_rect(&self, shift_down: bool, alt_down: bool) -> Option<[i32; 4]> {
        let Self::Create {
            anchor_px,
            current_px,
            ..
        } = *self
        else {
            return None;
        };
        let mut dx = current_px.x - anchor_px.x;
        let mut dy = current_px.y - anchor_px.y;
        if shift_down {
            let side = dx.abs().max(dy.abs());
            dx = if dx < 0.0 { -side } else { side };
            dy = if dy < 0.0 { -side } else { side };
        }
        let (x0, y0, x1, y1) = if alt_down {
            (
                anchor_px.x - dx.abs(),
                anchor_px.y - dy.abs(),
                anchor_px.x + dx.abs(),
                anchor_px.y + dy.abs(),
            )
        } else {
            (
                anchor_px.x.min(anchor_px.x + dx),
                anchor_px.y.min(anchor_px.y + dy),
                anchor_px.x.max(anchor_px.x + dx),
                anchor_px.y.max(anchor_px.y + dy),
            )
        };
        Some([
            x0.round() as i32,
            y0.round() as i32,
            x1.round() as i32,
            y1.round() as i32,
        ])
    }
}

#[derive(Debug, Default)]
pub struct BrushCanvasState {
    pub stroke_active: bool,
    pub stroke_doc_id: Option<DocumentId>,
    pub last_stroke_end_px: Option<(DocumentId, Option<LayerId>, EditorTool, [f32; 2])>,
    pub hud_resize_drag: Option<(Pos2, f32, f32)>,
    pub hud_preview_until: Option<f64>,
    pub eyedropper_drag: Option<[u8; 3]>,
    pub eyedropper_sampled: Option<[u8; 3]>,
}

pub struct CanvasInteractionOutput {
    pub intents: Vec<EditorUiIntent>,
    pub cursor_doc_px: Option<(i32, i32)>,
    pub context_menu_click: Option<(Pos2, Option<[i32; 2]>)>,
}

type ResizePreviewKey = (DocumentId, u64, u32, u32, EditorResample, Option<[u8; 4]>);

/// Long-lived per-window canvas rendering & async compositor state owned by `EditorEguiApp`.
#[derive(Clone)]
struct TransformPreviewTextures {
    preview: egui::TextureHandle,
    cutout: Option<([f32; 4], egui::TextureHandle)>,
}

type TransformPreviewCache = (
    DocumentId,
    u64,
    Option<LayerId>,
    Option<u64>,
    TransformTargetKind,
    LayerEditTarget,
    TransformPreviewTextures,
);

pub struct CanvasPipelineState {
    gpu_pool: TiledViewportPool,
    worker: CompositorWorker,
    last_doc_id: Option<DocumentId>,
    last_structural_gen: u64,
    last_doc_revision: u64,
    last_pixel_revision: u64,
    last_uploaded_revision: u64,
    in_flight_tiles: HashSet<(DocumentId, u64, u8, u32, u32)>,
    in_flight_overview: bool,
    deferred_overview_dirty_rect: Option<[u32; 4]>,
    gpu_uploads_total: u64,
    gpu_uploaded_bytes_total: u64,
    gpu_cache_hits_total: u64,
    gpu_cache_misses_total: u64,
    gpu_uploads_last_frame: u64,
    idle_gpu_uploads_total: u64,
    last_pan: [f32; 2],
    last_zoom: f32,
    frame_times_ms: VecDeque<f32>,
    last_frame_instant: Option<Instant>,
    quick_mask_cache_key: Option<(DocumentId, u64)>,
    quick_mask_tex: Option<egui::TextureHandle>,
    mask_view_cache_key: Option<(DocumentId, LayerId, u64, MaskViewMode)>,
    mask_view_tex: Option<egui::TextureHandle>,
    src_preview_cache: Option<(DocumentId, u64, u32, u32, Vec<u8>)>,
    resize_preview_key: Option<ResizePreviewKey>,
    resize_preview_tex: Option<egui::TextureHandle>,
    transform_preview: Option<TransformPreviewCache>,
    gradient_preview: Option<(u64, egui::TextureHandle)>,
}

impl CanvasPipelineState {
    pub fn new(doc_store: SharedDocumentStore, config: &EditorConfig) -> Self {
        let cpu_budget = u64::from(config.performance.cpu_tile_cache_mib.max(16)) * 1024 * 1024;
        let gpu_budget = (config.performance.gpu_tile_budget_mib.max(16) as usize) * 1024 * 1024;
        Self {
            gpu_pool: TiledViewportPool::new(gpu_budget),
            worker: CompositorWorker::spawn(doc_store, cpu_budget),
            last_doc_id: None,
            last_structural_gen: 0,
            last_doc_revision: 0,
            last_pixel_revision: 0,
            last_uploaded_revision: 0,
            in_flight_tiles: HashSet::new(),
            in_flight_overview: false,
            deferred_overview_dirty_rect: None,
            gpu_uploads_total: 0,
            gpu_uploaded_bytes_total: 0,
            gpu_cache_hits_total: 0,
            gpu_cache_misses_total: 0,
            gpu_uploads_last_frame: 0,
            idle_gpu_uploads_total: 0,
            last_pan: [0.0, 0.0],
            last_zoom: 1.0,
            frame_times_ms: VecDeque::with_capacity(FRAME_TIME_HISTORY_CAP),
            last_frame_instant: None,
            quick_mask_cache_key: None,
            quick_mask_tex: None,
            mask_view_cache_key: None,
            mask_view_tex: None,
            src_preview_cache: None,
            resize_preview_key: None,
            resize_preview_tex: None,
            transform_preview: None,
            gradient_preview: None,
        }
    }

    pub fn update_budgets(&mut self, config: &EditorConfig) {
        let cpu_budget = u64::from(config.performance.cpu_tile_cache_mib.max(16)) * 1024 * 1024;
        self.worker.set_cpu_cache_budget_bytes(cpu_budget);
    }

    pub fn evict_closed_documents(&mut self, open_doc_ids: &HashSet<DocumentId>) {
        if let Some(last) = self.last_doc_id
            && !open_doc_ids.contains(&last)
        {
            self.worker.evict_document(last);
            self.gpu_pool.clear_document();
            self.last_doc_id = None;
            self.last_structural_gen = 0;
            self.last_doc_revision = 0;
            self.last_pixel_revision = 0;
            self.last_uploaded_revision = 0;
            self.in_flight_tiles.clear();
            self.in_flight_overview = false;
            self.deferred_overview_dirty_rect = None;
            self.quick_mask_cache_key = None;
            self.quick_mask_tex = None;
            self.mask_view_cache_key = None;
            self.mask_view_tex = None;
            self.src_preview_cache = None;
            self.resize_preview_key = None;
            self.resize_preview_tex = None;
        }
    }

    pub fn mark_canvas_rect_stale(&mut self, bbox: [i32; 4], doc_w: u32, doc_h: u32) {
        let x0 = bbox[0].max(0) as u32;
        let y0 = bbox[1].max(0) as u32;
        let x1 = (bbox[2].max(0) as u32).min(doc_w);
        let y1 = (bbox[3].max(0) as u32).min(doc_h);
        if x0 < x1 && y0 < y1 && self.last_structural_gen != 0 {
            let level_dims = build_level_dims(doc_w, doc_h);
            self.gpu_pool.mark_canvas_rect_stale(
                self.last_structural_gen,
                [x0, y0, x1, y1],
                &level_dims,
            );
        }
    }

    pub fn invalidate_live_mask_overlays(&mut self, quick_mask: bool, mask_view: bool) {
        if quick_mask {
            self.quick_mask_cache_key = None;
        }
        if mask_view {
            self.mask_view_cache_key = None;
        }
    }

    fn record_frame_time(&mut self) -> (f32, f32, f32) {
        let now = Instant::now();
        if let Some(prev) = self.last_frame_instant {
            let dt_ms = prev.elapsed().as_secs_f32() * 1000.0;
            // Ignore idle pauses (> 500ms) so rolling p50/p95/p99 reflect active frame render times
            if dt_ms <= 500.0 {
                if self.frame_times_ms.len() >= FRAME_TIME_HISTORY_CAP {
                    self.frame_times_ms.pop_front();
                }
                self.frame_times_ms.push_back(dt_ms);
            }
        }
        self.last_frame_instant = Some(now);
        compute_percentiles(&self.frame_times_ms)
    }
}

fn compute_percentiles(samples: &VecDeque<f32>) -> (f32, f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted: Vec<f32> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let pick = |p: f32| -> f32 {
        let idx = (((sorted.len() - 1) as f32) * p).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    };
    (pick(0.50), pick(0.95), pick(0.99))
}

fn resolve_backdrop_color(config: &EditorConfig) -> Color32 {
    match config.appearance.canvas_bg_mode {
        CanvasBackgroundMode::DarkNeutral => Color32::from_rgb(30, 30, 32),
        CanvasBackgroundMode::Charcoal => Color32::from_rgb(40, 40, 44),
        CanvasBackgroundMode::LightNeutral => Color32::from_rgb(216, 216, 220),
        CanvasBackgroundMode::Custom => parse_hex_rgb(&config.appearance.canvas_bg_custom)
            .map(|[r, g, b]| Color32::from_rgb(r, g, b))
            .unwrap_or(Color32::from_rgb(32, 32, 36)),
    }
}

pub fn parse_hex_rgb(hex: &str) -> Option<[u8; 3]> {
    let h = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Computes the DPI-aware fit zoom (`1.0 == 1:1 physical pixels`) for a document inside `canvas_area`.
pub fn compute_editor_fit_zoom(canvas_area: Rect, doc_w: u32, doc_h: u32, ppp: f32) -> f32 {
    let pad = 32.0;
    let max_w = (canvas_area.width() - pad * 2.0).max(32.0);
    let max_h = (canvas_area.height() - pad * 2.0).max(32.0);
    let scale = ppp.clamp(0.5, 4.0);
    ((max_w * scale) / doc_w.max(1) as f32)
        .min((max_h * scale) / doc_h.max(1) as f32)
        .clamp(0.05, 16.0)
}

/// Builds the shared DPI-aware [`ViewportTransform`] for the editor canvas (`zoom = 1.0` maps 1
/// document pixel to 1 physical screen pixel regardless of `pixels_per_point`).
pub fn editor_viewport_transform(
    canvas_area: Rect,
    doc_w: u32,
    doc_h: u32,
    zoom: f32,
    pan: Vec2,
    ppp: f32,
) -> ViewportTransform {
    compute_viewport_transform_dpi(
        canvas_area,
        [doc_w.max(1), doc_h.max(1)],
        zoom,
        [pan.x, pan.y],
        false,
        ppp,
    )
}

#[allow(clippy::too_many_arguments)]
fn ensure_transform_preview_textures(
    ctx: &egui::Context,
    pipeline: &mut CanvasPipelineState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    session: &TransformSession,
) -> Option<TransformPreviewTextures> {
    // SelectionOnly transforms the selection outline itself (rendered as live marching ants),
    // never the layer pixels.
    if session.target == TransformTargetKind::SelectionOnly {
        return None;
    }
    let selection_revision = doc.selection.as_ref().map(|selection| selection.revision);
    let key = (
        session.doc_id,
        doc.doc_revision,
        doc.active_layer_id,
        selection_revision,
        session.target,
        doc.active_edit_target,
    );
    if let Some((doc_id, revision, layer_id, sel_rev, target, edit_target, cached)) =
        &pipeline.transform_preview
        && (
            *doc_id,
            *revision,
            *layer_id,
            *sel_rev,
            *target,
            *edit_target,
        ) == key
    {
        return Some(cached.clone());
    }
    let target_layer_id = doc.active_layer_id;
    let Ok(guard) = doc_store.read() else {
        return None;
    };
    let document = guard.get(session.doc_id)?;
    let layer = document
        .layers
        .iter()
        .find(|layer| Some(layer.meta.id) == target_layer_id)?;
    let src = session.src_rect;
    let src_w = (src[2] - src[0]).max(1.0);
    let src_h = (src[3] - src[1]).max(1.0);
    let scale = (src_w.max(src_h) / 1024.0).max(1.0);
    let pw = (src_w / scale).round().max(1.0) as usize;
    let ph = (src_h / scale).round().max(1.0) as usize;
    let mut rgba = vec![0u8; pw * ph * 4];
    let mut cutout = None;

    if doc.active_edit_target == LayerEditTarget::Mask {
        let mask = layer.mask.as_ref()?;
        let mox = f64::from(layer.meta.mask_offset_x);
        let moy = f64::from(layer.meta.mask_offset_y);
        for py in 0..ph {
            for px in 0..pw {
                let dx = src[0] + (px as f64 + 0.5) * (src_w / pw as f64);
                let dy = src[1] + (py as f64 + 0.5) * (src_h / ph as f64);
                let lx = (dx - mox).floor() as i64;
                let ly = (dy - moy).floor() as i64;
                let a = mask.get_alpha(lx, ly);
                let dst = (py * pw + px) * 4;
                rgba[dst..dst + 4].copy_from_slice(&[220, 48, 48, (u16::from(255 - a) / 2) as u8]);
            }
        }
    } else {
        let surface = layer.render_surface()?;
        let use_sel_mask = layer.raster_surface().is_some() && document.selection().is_some();
        let ox = f64::from(layer.meta.offset_x);
        let oy = f64::from(layer.meta.offset_y);
        let sel_ref = document.selection();
        for py in 0..ph {
            for px in 0..pw {
                let dx = src[0] + (px as f64 + 0.5) * (src_w / pw as f64);
                let dy = src[1] + (py as f64 + 0.5) * (src_h / ph as f64);
                let lx = (dx - ox).floor() as i64;
                let ly = (dy - oy).floor() as i64;
                let mut sample = surface.get_pixel(lx, ly);
                if use_sel_mask && let Some(selection) = sel_ref {
                    let sa = selection.alpha_at(dx.floor() as i32, dy.floor() as i32);
                    sample[3] = ((u16::from(sample[3]) * u16::from(sa) + 127) / 255) as u8;
                }
                let dst = (py * pw + px) * 4;
                rgba[dst..dst + 4].copy_from_slice(&sample);
            }
        }

        // Build the cut-out backdrop for `src_rect` (clamped to canvas) so lifted selection
        // pixels or lifted layer pixels disappear from their original spot during live preview.
        let cx0 = src[0].floor().max(0.0);
        let cy0 = src[1].floor().max(0.0);
        let cx1 = src[2].ceil().min(f64::from(document.canvas_width));
        let cy1 = src[3].ceil().min(f64::from(document.canvas_height));
        let cw_doc = cx1 - cx0;
        let ch_doc = cy1 - cy0;
        if cw_doc >= 1.0 && ch_doc >= 1.0 {
            let c_scale = (cw_doc.max(ch_doc) / 1024.0).max(1.0);
            let cw = (cw_doc / c_scale).round().max(1.0) as usize;
            let ch = (ch_doc / c_scale).round().max(1.0) as usize;
            let bg_rgba = if doc.canvas_background_visible {
                doc.canvas_background
                    .map(|[r, g, b]| [r, g, b, 255])
                    .unwrap_or([0, 0, 0, 0])
            } else {
                [0, 0, 0, 0]
            };
            let lifted_ids: Vec<LayerId> = if use_sel_mask {
                vec![layer.meta.id]
            } else if !doc.selected_layer_ids.is_empty() {
                doc.selected_layer_ids.clone()
            } else {
                vec![layer.meta.id]
            };
            let mut cut_rgba = vec![0u8; cw * ch * 4];
            for py in 0..ch {
                let dy = cy0 + (py as f64 + 0.5) * (ch_doc / ch as f64);
                let iy = dy.floor() as i32;
                for px in 0..cw {
                    let dx = cx0 + (px as f64 + 0.5) * (cw_doc / cw as f64);
                    let ix = dx.floor() as i32;
                    let mut acc = bg_rgba;
                    let sa = if use_sel_mask {
                        sel_ref.map(|s| s.alpha_at(ix, iy)).unwrap_or(0)
                    } else {
                        0
                    };
                    for l in &document.layers {
                        if !l.meta.visible || l.meta.opacity <= 0.0 {
                            continue;
                        }
                        let is_lifted = lifted_ids.contains(&l.meta.id);
                        if is_lifted && !use_sel_mask {
                            // Whole-layer transform: hide the lifted layer at its original spot
                            continue;
                        }
                        let Some(surf) = l.render_surface() else {
                            continue;
                        };
                        let lx = (dx - f64::from(l.meta.offset_x)).floor() as i64;
                        let ly = (dy - f64::from(l.meta.offset_y)).floor() as i64;
                        let mut p = surf.get_pixel(lx, ly);
                        if is_lifted && use_sel_mask && sa > 0 {
                            // Cut out the selected pixels from the active raster layer
                            p[3] = ((u16::from(p[3]) * u16::from(255 - sa) + 127) / 255) as u8;
                        }
                        if p[3] == 0 {
                            continue;
                        }
                        let mask_a = if l.meta.mask_enabled
                            && let Some(m) = &l.mask
                        {
                            let mlx = (dx - f64::from(l.meta.mask_offset_x)).floor() as i64;
                            let mly = (dy - f64::from(l.meta.mask_offset_y)).floor() as i64;
                            m.get_alpha(mlx, mly)
                        } else {
                            255
                        };
                        if mask_a == 0 {
                            continue;
                        }
                        acc = editor_core::composite_pixel_straight(
                            acc,
                            p,
                            l.meta.opacity,
                            mask_a,
                            255,
                            l.meta.blend_mode,
                        );
                    }
                    let dst = (py * cw + px) * 4;
                    cut_rgba[dst..dst + 4].copy_from_slice(&acc);
                }
            }
            let cut_img = egui::ColorImage::from_rgba_unmultiplied([cw, ch], &cut_rgba);
            let cut_tex = ctx.load_texture(
                format!("photon-transform-cutout-{}-{}", session.doc_id.0, key.1),
                cut_img,
                egui::TextureOptions::LINEAR,
            );
            cutout = Some(([cx0 as f32, cy0 as f32, cx1 as f32, cy1 as f32], cut_tex));
        }
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([pw, ph], &rgba);
    let tex = ctx.load_texture(
        format!("photon-transform-preview-{}-{}", session.doc_id.0, key.1),
        image,
        egui::TextureOptions::LINEAR,
    );
    let textures = TransformPreviewTextures {
        preview: tex,
        cutout,
    };
    pipeline.transform_preview = Some((key.0, key.1, key.2, key.3, key.4, key.5, textures.clone()));
    Some(textures)
}

fn hash_gradient_preview_key(
    doc: &DocumentSummary,
    params: &editor_protocol::GradientParams,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    doc.id.0.hash(&mut h);
    doc.doc_revision.hash(&mut h);
    doc.selection.map(|s| s.revision).hash(&mut h);
    doc.active_edit_target.hash(&mut h);
    params.start[0].to_bits().hash(&mut h);
    params.start[1].to_bits().hash(&mut h);
    params.end[0].to_bits().hash(&mut h);
    params.end[1].to_bits().hash(&mut h);
    params.kind.hash(&mut h);
    params.repeat.hash(&mut h);
    (params.blend_mode as u8).hash(&mut h);
    params.opacity.to_bits().hash(&mut h);
    params.reverse.hash(&mut h);
    params.dither.hash(&mut h);
    for s in &params.stops {
        s.pos.to_bits().hash(&mut h);
        s.color.hash(&mut h);
        s.alpha.to_bits().hash(&mut h);
    }
    h.finish()
}

fn ensure_gradient_preview_texture(
    ctx: &egui::Context,
    pipeline: &mut CanvasPipelineState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    params: &editor_protocol::GradientParams,
) -> Option<egui::TextureHandle> {
    if (params.end[0] - params.start[0]).hypot(params.end[1] - params.start[1]) < 1e-3 {
        return None;
    }
    let key = hash_gradient_preview_key(doc, params);
    if let Some((cached_key, tex)) = &pipeline.gradient_preview
        && *cached_key == key
    {
        return Some(tex.clone());
    }
    let dw = doc.width.max(1) as f64;
    let dh = doc.height.max(1) as f64;
    let scale = (dw.max(dh) / 512.0).max(1.0);
    let pw = (dw / scale).round().max(1.0) as usize;
    let ph = (dh / scale).round().max(1.0) as usize;
    let ramp = editor_core::normalize_gradient_ramp(&params.stops);
    let guard = doc_store.read().ok();
    let sel_opt = guard
        .as_ref()
        .and_then(|g| g.get(doc.id))
        .and_then(|d| d.selection().cloned());
    let mut rgba = vec![0u8; pw * ph * 4];
    for py in 0..ph {
        let cy = ((py as f64 + 0.5) * (dh / ph as f64)).floor() as i32;
        for px in 0..pw {
            let cx = ((px as f64 + 0.5) * (dw / pw as f64)).floor() as i32;
            let sa = sel_opt.as_ref().map(|s| s.alpha_at(cx, cy)).unwrap_or(255);
            if sa == 0 {
                continue;
            }
            let mut g = editor_core::evaluate_gradient_pixel(cx, cy, params, &ramp);
            if sa < 255 {
                g[3] = ((u16::from(g[3]) * u16::from(sa) + 127) / 255) as u8;
            }
            let dst = (py * pw + px) * 4;
            rgba[dst..dst + 4].copy_from_slice(&g);
        }
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([pw, ph], &rgba);
    let tex = ctx.load_texture(
        format!("photon-gradient-preview-{}", doc.id.0),
        image,
        egui::TextureOptions::LINEAR,
    );
    pipeline.gradient_preview = Some((key, tex.clone()));
    Some(tex)
}

#[allow(clippy::too_many_arguments)]
pub fn render_canvas_stage(
    ui: &mut Ui,
    state: &EditorState,
    config: &EditorConfig,
    doc_store: &SharedDocumentStore,
    diag_slot: &DiagnosticsSlot,
    pipeline: &mut CanvasPipelineState,
    zoom: &mut f32,
    pan: &mut Vec2,
    fit_requested: &mut bool,
    move_drag: &mut Option<MoveLayerDragState>,
    guide_drag: &mut Option<GuideDragState>,
    selection_drag: &mut Option<SelectionDragState>,
    selection_opts: SelectionToolOptions,
    paint_opts: &mut PaintToolOptions,
    brush_canvas: &mut BrushCanvasState,
    fill_opts: &FillToolOptions,
    gradient_opts: &GradientToolOptions,
    gradient_draft: &mut Option<GradientDraftState>,
    liquify_opts: LiquifyToolOptions,
    liquify_drag: &mut Option<LiquifyDragState>,
    crop_tool: &mut CropToolState,
    shape_opts: &ShapeToolOptions,
    pen_draft: &mut PenDraftState,
    text_opts: &TextToolOptions,
    transform_session: &mut Option<TransformSession>,
    vector_canvas: &mut VectorCanvasState,
    mask_view: Option<(LayerId, MaskViewMode)>,
    resize_preview: Option<&CanvasResizePreview>,
    filter_preview_tex: Option<&egui::TextureHandle>,
    has_modal: bool,
    next_gesture_seq: &mut u64,
    semantics: &mut SemanticCollector,
) -> CanvasInteractionOutput {
    pipeline.worker.bind_egui_context(ui.ctx());
    let (p50, p95, p99) = pipeline.record_frame_time();

    let pal = active_palette(ui.ctx());
    let avail = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(avail, Sense::click_and_drag());
    let painter = ui.painter_at(avail);

    // Fill workspace backdrop
    painter.rect_filled(avail, 0.0, resolve_backdrop_color(config));

    push_semantic(
        semantics,
        "editor-canvas-stage",
        "canvas",
        "Editor Canvas",
        avail,
        false,
    );

    let Some(doc) = state.active_document() else {
        brush_canvas.stroke_active = false;
        brush_canvas.stroke_doc_id = None;
        brush_canvas.hud_resize_drag = None;
        brush_canvas.eyedropper_drag = None;
        brush_canvas.eyedropper_sampled = None;
        if pipeline.last_doc_id.is_some() {
            pipeline.gpu_pool.clear_document();
            pipeline.worker.set_active_document(None, 0, 0);
            pipeline.last_doc_id = None;
            pipeline.last_structural_gen = 0;
            pipeline.last_doc_revision = 0;
            pipeline.last_pixel_revision = 0;
            pipeline.last_uploaded_revision = 0;
            pipeline.in_flight_tiles.clear();
            pipeline.in_flight_overview = false;
            pipeline.deferred_overview_dirty_rect = None;
            pipeline.quick_mask_cache_key = None;
            pipeline.quick_mask_tex = None;
            pipeline.mask_view_cache_key = None;
            pipeline.mask_view_tex = None;
            pipeline.src_preview_cache = None;
            pipeline.resize_preview_key = None;
            pipeline.resize_preview_tex = None;
        }
        sync_diagnostics_slot(diag_slot, pipeline, (p50, p95, p99));
        let empty_out = empty_state(
            ui,
            avail,
            &EmptyStateSpec::new(Icon::Edit, "Photon Editor")
                .action("Open File…", Some(Icon::OpenFile))
                .secondary_action("New File…", Some(Icon::NewFile)),
        );
        let mut intents = Vec::new();
        if empty_out.action_rect != Rect::NOTHING {
            push_semantic(
                semantics,
                "btn-empty-open-image",
                "button",
                "Open File",
                empty_out.action_rect,
                false,
            );
        }
        if empty_out.secondary_action_rect != Rect::NOTHING {
            push_semantic(
                semantics,
                "btn-empty-new-doc",
                "button",
                "New File",
                empty_out.secondary_action_rect,
                false,
            );
        }
        if empty_out.action_clicked {
            intents.push(EditorUiIntent::OpenFileDialog);
        }
        if empty_out.secondary_action_clicked {
            intents.push(EditorUiIntent::OpenNewDocModal);
        }
        let context_menu_click = if resp.secondary_clicked() {
            resp.interact_pointer_pos()
                .or_else(|| ui.input(|i| i.pointer.hover_pos()))
                .map(|pos| (pos, None))
        } else {
            None
        };
        return CanvasInteractionOutput {
            intents,
            cursor_doc_px: None,
            context_menu_click,
        };
    };

    let ruler_off = if state.show_rulers {
        RULER_THICKNESS
    } else {
        0.0
    };
    let canvas_area = Rect::from_min_max(
        Pos2::new(avail.left() + ruler_off, avail.top() + ruler_off),
        avail.right_bottom(),
    );

    let ppp = ui.ctx().pixels_per_point().clamp(0.5, 4.0);

    // Phase 1: Pure Input Routing (never triggers document recomposition on pan/zoom)
    let (intents, hovered_guide_id, suppress_context_menu) = handle_canvas_input(
        ui,
        &resp,
        avail,
        canvas_area,
        state,
        doc,
        doc_store,
        pipeline,
        zoom,
        pan,
        fit_requested,
        move_drag,
        guide_drag,
        selection_drag,
        selection_opts,
        paint_opts,
        brush_canvas,
        fill_opts,
        gradient_opts,
        gradient_draft,
        liquify_opts,
        liquify_drag,
        crop_tool,
        shape_opts,
        pen_draft,
        text_opts,
        transform_session,
        vector_canvas,
        mask_view.is_some(),
        has_modal,
        next_gesture_seq,
        ppp,
    );

    // Build DPI-aware ViewportTransform shared with comp-egui-viewport (`100% == 1:1 physical px`)
    let tf = editor_viewport_transform(canvas_area, doc.width, doc.height, *zoom, *pan, ppp);
    let doc_rect = tf.image_rect;

    // Phase 2: Incremental Compositor Sync + Anti-Double-Compositing GPU Tile Presentation
    let stage_painter = ui.painter_at(canvas_area);
    let visible_doc = doc_rect.intersect(canvas_area);
    if visible_doc.is_positive() {
        paint_alpha_checkerboard(&stage_painter, visible_doc, 10.0);
    }

    let is_interacting = move_drag.is_some() || brush_canvas.stroke_active;
    sync_and_paint_tiled_canvas(
        ui.ctx(),
        &stage_painter,
        canvas_area,
        doc,
        doc_store,
        pipeline,
        tf,
        *pan,
        *zoom,
        is_interacting,
    );

    // Phase 2.4: Live Preview overlay for Adjustment/Filter modals (painted BEFORE Quick Mask &
    // Selection Marching Ants so the selection outline remains crisp and visible on top).
    if let Some(tex) = filter_preview_tex {
        let img_rect = tf.image_rect;
        stage_painter.image(
            tex.id(),
            img_rect,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    // Phase 2.45: Live Transform cutout + warped preview (painted BEFORE Marching Ants so the
    // transformed selection outline stays crisp on top, and original lifted pixels appear cut out).
    if let Some(sess) = transform_session.as_ref()
        && sess.doc_id == doc.id
        && let Some(textures) =
            ensure_transform_preview_textures(ui.ctx(), pipeline, doc, doc_store, sess)
    {
        if let Some(([cx0, cy0, cx1, cy1], cut_tex)) = &textures.cutout {
            let cut_min = tf.image_to_screen_pos(Vec2::new(*cx0, *cy0));
            let cut_max = tf.image_to_screen_pos(Vec2::new(*cx1, *cy1));
            let cut_rect = Rect::from_min_max(cut_min, cut_max);
            let vis_cut = cut_rect.intersect(visible_doc);
            if vis_cut.is_positive() {
                // Repaint aligned checkerboard in the cut-out rect to erase original lifted pixels
                let clipped = stage_painter.with_clip_rect(vis_cut);
                paint_alpha_checkerboard(&clipped, visible_doc, 10.0);
                clipped.image(
                    cut_tex.id(),
                    cut_rect,
                    Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        if let Ok(compiled) = CompiledTransform::compile(&sess.to_transform_spec()) {
            let grid_n: usize = if sess.use_homography || sess.mode == super::TransformMode::Warp {
                12
            } else {
                1
            };
            let stride = grid_n + 1;
            let [x0, y0, x1, y1] = sess.src_rect;
            let w = x1 - x0;
            let h = y1 - y0;
            let mut mesh = egui::Mesh::default();
            let mut valid = true;
            for iy in 0..=grid_n {
                let v = iy as f64 / grid_n as f64;
                let sy = y0 + v * h;
                for ix in 0..=grid_n {
                    let u = ix as f64 / grid_n as f64;
                    let sx = x0 + u * w;
                    let Some(dst) = compiled.forward(sx, sy) else {
                        valid = false;
                        break;
                    };
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: tf.image_to_screen_pos(Vec2::new(dst[0] as f32, dst[1] as f32)),
                        uv: Pos2::new(u as f32, v as f32),
                        color: Color32::WHITE,
                    });
                }
                if !valid {
                    break;
                }
            }
            if valid {
                for iy in 0..grid_n {
                    for ix in 0..grid_n {
                        let tl = (iy * stride + ix) as u32;
                        let tr = tl + 1;
                        let bl = ((iy + 1) * stride + ix) as u32;
                        let br = bl + 1;
                        mesh.add_triangle(tl, tr, br);
                        mesh.add_triangle(tl, br, bl);
                    }
                }
                mesh.texture_id = textures.preview.id();
                stage_painter.add(egui::Shape::mesh(mesh));
            }
        }
    }

    // Phase 2.46: Live Gradient preview (painted BEFORE Marching Ants so selection outline stays crisp)
    if state.active_tool == EditorTool::Gradient
        && let Some(draft) = gradient_draft.as_ref()
        && draft.doc_id == doc.id
    {
        let gparams =
            gradient_opts.to_params(draft.start, draft.end, state.fg_color, state.bg_color);
        if let Some(tex) =
            ensure_gradient_preview_texture(ui.ctx(), pipeline, doc, doc_store, &gparams)
        {
            stage_painter.image(
                tex.id(),
                doc_rect,
                Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }

    // Phase 2.5: Quick Mask Mode (Q) Rubylith overlay (cached GPU texture, 0 idle repaints)
    if state.quick_mask_mode {
        paint_quick_mask_overlay(ui.ctx(), &stage_painter, doc, doc_store, pipeline, tf);
    }

    // Phase 2.6: Layer Mask View overlay (Alt+Click Solo grayscale / `\` Rubylith)
    if let Some((lid, mode)) = mask_view
        && mode != MaskViewMode::Normal
    {
        paint_layer_mask_view_overlay(
            ui.ctx(),
            &stage_painter,
            doc,
            doc_store,
            pipeline,
            tf,
            lid,
            mode,
        );
    }

    // Phase 3: Crisp Overlays via egui::Painter (never passed through image AA/filters)
    let active_snaps: &[ActiveSnapLine] = if let Some(d) = move_drag.as_ref()
        && !d.active_snaps.is_empty()
    {
        d.active_snaps.as_slice()
    } else {
        vector_canvas.active_snaps.as_slice()
    };
    paint_canvas_overlays(
        ui.ctx(),
        &painter,
        &stage_painter,
        avail,
        canvas_area,
        state,
        doc,
        doc_store,
        tf,
        ppp,
        pal.border_strong,
        pal.accent,
        pal.bg_surface,
        pal.border,
        pal.text_muted,
        ui.input(|i| i.pointer.hover_pos()),
        hovered_guide_id,
        guide_drag.as_ref(),
        selection_drag.as_ref(),
        crop_tool,
        transform_session.as_ref(),
        active_snaps,
    );
    if !vector_canvas.active_distance_guides.is_empty() {
        paint_distance_guides(&stage_painter, tf, &vector_canvas.active_distance_guides);
    }

    if let Some(preview) = resize_preview {
        paint_resize_preview_overlay(
            ui.ctx(),
            &stage_painter,
            canvas_area,
            doc,
            doc_store,
            pipeline,
            tf,
            preview,
            pal.accent,
        );
    }

    // Phase 3.4: Vector / Shape / Pen / PathSelect / Free Transform overlays
    {
        let shift_down = ui.input(|i| i.modifiers.shift);
        let alt_down = ui.input(|i| i.modifiers.alt);
        paint_vector_and_transform_overlays(
            &stage_painter,
            state,
            doc,
            doc_store,
            &tf,
            pal.accent,
            shift_down,
            alt_down,
            shape_opts,
            pen_draft,
            transform_session.as_ref(),
            vector_canvas,
            None,
        );
    }

    // Phase 3.45: Interactive Gradient Start/End handle overlay
    if state.active_tool == EditorTool::Gradient
        && let Some(draft) = gradient_draft.as_ref()
        && draft.doc_id == doc.id
    {
        let p0 = tf.image_to_screen_pos(Vec2::new(draft.start[0] as f32, draft.start[1] as f32));
        let p1 = tf.image_to_screen_pos(Vec2::new(draft.end[0] as f32, draft.end[1] as f32));
        let stops = gradient_opts.effective_stops(state.fg_color, state.bg_color);
        let c0 = stops
            .first()
            .map(|s| Color32::from_rgb(s.color[0], s.color[1], s.color[2]))
            .unwrap_or(Color32::BLACK);
        let c1 = stops
            .last()
            .map(|s| Color32::from_rgb(s.color[0], s.color[1], s.color[2]))
            .unwrap_or(Color32::WHITE);
        stage_painter.line_segment(
            [p0, p1],
            Stroke::new(3.0, Color32::from_rgba_unmultiplied(0, 0, 0, 170)),
        );
        stage_painter.line_segment([p0, p1], Stroke::new(1.5, Color32::WHITE));
        for (pos, fill) in [(p0, c0), (p1, c1)] {
            stage_painter.circle_filled(pos, 6.0, fill);
            stage_painter.circle_stroke(pos, 6.0, Stroke::new(2.0, Color32::WHITE));
            stage_painter.circle_stroke(pos, 7.2, Stroke::new(1.2, pal.accent));
        }
    }

    // Phase 3.46: Liquify brush radius cursor ring
    if !has_modal
        && transform_session.is_none()
        && state.active_tool == EditorTool::Liquify
        && let Some(hpos) = ui.input(|i| i.pointer.hover_pos())
        && canvas_area.contains(hpos)
    {
        let r_pt = (liquify_opts.radius_px * tf.effective_scale).max(4.0);
        stage_painter.circle_stroke(
            hpos,
            r_pt,
            Stroke::new(2.0, Color32::from_rgba_unmultiplied(0, 0, 0, 180)),
        );
        stage_painter.circle_stroke(hpos, r_pt, Stroke::new(1.0, Color32::WHITE));
        stage_painter.circle_filled(hpos, 1.5, pal.accent);
    }

    // Phase 3.5: Paint Tool Overlays (Dual-Ring Brush Cursor, Size/Hardness HUD, 2-Half Eyedropper Loupe)
    paint_brush_and_eyedropper_overlays(
        ui,
        &resp,
        &stage_painter,
        canvas_area,
        state,
        tf,
        paint_opts,
        brush_canvas,
        has_modal,
    );

    // Cursor coordinates in document pixels via ViewportTransform::screen_to_image_px
    let cursor_doc_px = ui.input(|i| i.pointer.hover_pos()).and_then(|pos| {
        if canvas_area.contains(pos) {
            let img_pt = tf.screen_to_image_px(pos);
            Some((img_pt.x.floor() as i32, img_pt.y.floor() as i32))
        } else {
            None
        }
    });

    let context_menu_click = if !suppress_context_menu && resp.secondary_clicked() {
        resp.interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.hover_pos()))
            .map(|pos| {
                let doc_pt = if canvas_area.contains(pos) {
                    let img_pt = tf.screen_to_image_px(pos);
                    Some([img_pt.x.floor() as i32, img_pt.y.floor() as i32])
                } else {
                    None
                };
                (pos, doc_pt)
            })
    } else {
        None
    };

    sync_diagnostics_slot(diag_slot, pipeline, (p50, p95, p99));

    CanvasInteractionOutput {
        intents,
        cursor_doc_px,
        context_menu_click,
    }
}

fn hit_test_guide(
    pos: Pos2,
    canvas_area: Rect,
    doc: &DocumentSummary,
    tf: ViewportTransform,
) -> Option<(u64, GuideOrientation)> {
    if !canvas_area.contains(pos) {
        return None;
    }
    let mut best: Option<(f32, u64, GuideOrientation)> = None;
    for g in &doc.guides {
        let dist = match g.orientation {
            GuideOrientation::Vertical => {
                let sx = tf.image_to_screen_pos(Vec2::new(g.position_px, 0.0)).x;
                (pos.x - sx).abs()
            }
            GuideOrientation::Horizontal => {
                let sy = tf.image_to_screen_pos(Vec2::new(0.0, g.position_px)).y;
                (pos.y - sy).abs()
            }
        };
        if dist <= GUIDE_HIT_RADIUS_PT && best.is_none_or(|(bd, _, _)| dist < bd) {
            best = Some((dist, g.id, g.orientation));
        }
    }
    best.map(|(_, id, orient)| (id, orient))
}

fn effective_grid_snap_step(state: &EditorState, pt_per_px: f32) -> f32 {
    let major = state.grid_spacing_px.max(4) as f32;
    let subdiv = state.grid_subdivisions.max(1) as f32;
    if subdiv > 1.0 {
        let minor = major / subdiv;
        if minor * pt_per_px >= 5.0 {
            return minor;
        }
    }
    major
}

fn snap_kind_priority(kind: SnapKind) -> u8 {
    match kind {
        SnapKind::Guide => 0,
        SnapKind::CanvasCenter => 1,
        SnapKind::CanvasEdge => 2,
        SnapKind::LayerCenter => 3,
        SnapKind::LayerEdge => 4,
        SnapKind::Grid => 5,
    }
}

fn collect_axis_targets_excluding(
    state: &EditorState,
    doc: &DocumentSummary,
    orientation: GuideOrientation,
    exclude_layer_id: Option<LayerId>,
    exclude_items: &[(LayerId, editor_protocol::VectorItemId)],
    exclude_guide_id: Option<u64>,
) -> Vec<(f32, SnapKind)> {
    let mut targets = Vec::new();
    if state.snap_to_canvas {
        let dim = match orientation {
            GuideOrientation::Vertical => doc.width as f32,
            GuideOrientation::Horizontal => doc.height as f32,
        };
        targets.push((0.0, SnapKind::CanvasEdge));
        targets.push((dim * 0.5, SnapKind::CanvasCenter));
        targets.push((dim, SnapKind::CanvasEdge));
    }
    if state.snap_to_guides && state.show_guides {
        for g in &doc.guides {
            if g.orientation == orientation && Some(g.id) != exclude_guide_id {
                targets.push((g.position_px, SnapKind::Guide));
            }
        }
    }
    if state.snap_to_layers {
        for l in &doc.layers {
            if Some(l.id) == exclude_layer_id
                || !l.visible
                || exclude_items.iter().any(|(lid, _)| *lid == l.id)
            {
                continue;
            }
            if let Some([lx0, ly0, lx1, ly1]) = l.bounds_px {
                let (a, b) = match orientation {
                    GuideOrientation::Vertical => (lx0 as f32, lx1 as f32),
                    GuideOrientation::Horizontal => (ly0 as f32, ly1 as f32),
                };
                targets.push((a, SnapKind::LayerEdge));
                targets.push(((a + b) * 0.5, SnapKind::LayerCenter));
                targets.push((b, SnapKind::LayerEdge));
            }
        }
    }
    targets
}

fn collect_axis_targets(
    state: &EditorState,
    doc: &DocumentSummary,
    orientation: GuideOrientation,
    exclude_layer_id: Option<LayerId>,
    exclude_guide_id: Option<u64>,
) -> Vec<(f32, SnapKind)> {
    collect_axis_targets_excluding(
        state,
        doc,
        orientation,
        exclude_layer_id,
        &[],
        exclude_guide_id,
    )
}

fn snap_axis_anchors(
    anchors: &[f32],
    targets: &[(f32, SnapKind)],
    grid_step: Option<f32>,
    tol_px: f32,
    orientation: GuideOrientation,
) -> (f32, Option<ActiveSnapLine>) {
    let mut best: Option<(f32, u8, f32, f32, SnapKind)> = None;
    let consider = |best: &mut Option<(f32, u8, f32, f32, SnapKind)>,
                    anchor: f32,
                    target: f32,
                    kind: SnapKind| {
        let delta = target - anchor;
        let dist = delta.abs();
        if dist <= tol_px {
            let prio = snap_kind_priority(kind);
            let better = match *best {
                None => true,
                Some((bd, bp, _, _, _)) => {
                    dist < bd - 0.05 || ((dist - bd).abs() <= 0.05 && prio < bp)
                }
            };
            if better {
                *best = Some((dist, prio, delta, target, kind));
            }
        }
    };

    for &a in anchors {
        for &(t, kind) in targets {
            consider(&mut best, a, t, kind);
        }
        if let Some(step) = grid_step {
            let g = (a / step).round() * step;
            consider(&mut best, a, g, SnapKind::Grid);
        }
    }

    match best {
        Some((_, _, delta, pos, kind)) => (
            delta,
            Some(ActiveSnapLine {
                orientation,
                position_px: pos,
                kind,
            }),
        ),
        None => (0.0, None),
    }
}

/// Computes snapped `(offset_x, offset_y)` and active Smart Guide lines for a layer drag.
#[allow(clippy::too_many_arguments)]
fn compute_layer_snap(
    state: &EditorState,
    doc: &DocumentSummary,
    layer_id: LayerId,
    start_ox: i32,
    start_oy: i32,
    base_bounds_px: Option<[i32; 4]>,
    raw_ox: i32,
    raw_oy: i32,
    pt_per_px: f32,
) -> (i32, i32, Vec<ActiveSnapLine>) {
    if !state.snap_enabled {
        return (raw_ox, raw_oy, Vec::new());
    }
    let tol_px = (f32::from(state.snap_tolerance_pt.max(2)) / pt_per_px.max(1e-4)).max(1.0);
    let grid_step = if state.snap_to_grid && state.show_grid {
        Some(effective_grid_snap_step(state, pt_per_px))
    } else {
        None
    };

    let dx_from_start = raw_ox.saturating_sub(start_ox);
    let dy_from_start = raw_oy.saturating_sub(start_oy);
    let (x_anchors, y_anchors): (Vec<f32>, Vec<f32>) =
        if let Some([bx0, by0, bx1, by1]) = base_bounds_px {
            let x0 = (bx0.saturating_add(dx_from_start)) as f32;
            let x1 = (bx1.saturating_add(dx_from_start)) as f32;
            let y0 = (by0.saturating_add(dy_from_start)) as f32;
            let y1 = (by1.saturating_add(dy_from_start)) as f32;
            (vec![x0, (x0 + x1) * 0.5, x1], vec![y0, (y0 + y1) * 0.5, y1])
        } else {
            (vec![raw_ox as f32], vec![raw_oy as f32])
        };

    let x_targets =
        collect_axis_targets(state, doc, GuideOrientation::Vertical, Some(layer_id), None);
    let y_targets = collect_axis_targets(
        state,
        doc,
        GuideOrientation::Horizontal,
        Some(layer_id),
        None,
    );

    let (snap_dx, snap_line_x) = snap_axis_anchors(
        &x_anchors,
        &x_targets,
        grid_step,
        tol_px,
        GuideOrientation::Vertical,
    );
    let (snap_dy, snap_line_y) = snap_axis_anchors(
        &y_anchors,
        &y_targets,
        grid_step,
        tol_px,
        GuideOrientation::Horizontal,
    );

    let mut lines = Vec::new();
    if let Some(l) = snap_line_x {
        lines.push(l);
    }
    if let Some(l) = snap_line_y {
        lines.push(l);
    }

    (
        raw_ox.saturating_add(snap_dx.round() as i32),
        raw_oy.saturating_add(snap_dy.round() as i32),
        lines,
    )
}

fn collect_object_axis_targets(
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    orientation: GuideOrientation,
    exclude_layer_id: Option<LayerId>,
    exclude_items: &[(LayerId, editor_protocol::VectorItemId)],
) -> Vec<(f32, SnapKind)> {
    let mut targets = Vec::new();
    if !state.snap_to_layers {
        return targets;
    }
    let Ok(guard) = doc_store.read() else {
        return targets;
    };
    let Some(real_doc) = guard.get(doc.id) else {
        return targets;
    };
    for layer in &real_doc.layers {
        if !layer.meta.visible || Some(layer.meta.id) == exclude_layer_id {
            continue;
        }
        let Some(vdata) = layer.vector_data() else {
            continue;
        };
        let ox = layer.meta.offset_x as f32;
        let oy = layer.meta.offset_y as f32;
        for item in &vdata.items {
            if !item.visible || exclude_items.contains(&(layer.meta.id, item.id)) {
                continue;
            }
            if let Some([ix0, iy0, ix1, iy1]) = editor_core::vector::vector_item_bounds(item) {
                let (a, b) = match orientation {
                    GuideOrientation::Vertical => (ix0 + ox, ix1 + ox),
                    GuideOrientation::Horizontal => (iy0 + oy, iy1 + oy),
                };
                targets.push((a, SnapKind::LayerEdge));
                targets.push(((a + b) * 0.5, SnapKind::LayerCenter));
                targets.push((b, SnapKind::LayerEdge));
            }
        }
    }
    targets
}

/// Computes floating-point snap `(dx, dy)` and active Smart Guides for a moving bounding box
/// `[x0, y0, x1, y1]` (snapping left/center/right and top/center/bottom against canvas edges/center,
/// guides, visible layer edges/centers, individual vector object edges/centers, and pixel grid).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_rect_snap_f32(
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    rect: [f32; 4],
    exclude_layer_id: Option<LayerId>,
    exclude_items: &[(LayerId, editor_protocol::VectorItemId)],
    pt_per_px: f32,
    alt_down: bool,
) -> (f32, f32, Vec<ActiveSnapLine>) {
    if !state.snap_enabled || alt_down {
        return (0.0, 0.0, Vec::new());
    }
    let tol_px = (f32::from(state.snap_tolerance_pt.max(2)) / pt_per_px.max(1e-4)).max(1.0);
    let grid_step = if state.snap_to_grid && state.show_grid {
        Some(effective_grid_snap_step(state, pt_per_px))
    } else {
        None
    };

    let [x0, y0, x1, y1] = rect;
    let x_anchors = [x0, (x0 + x1) * 0.5, x1];
    let y_anchors = [y0, (y0 + y1) * 0.5, y1];

    let mut x_targets = collect_axis_targets_excluding(
        state,
        doc,
        GuideOrientation::Vertical,
        exclude_layer_id,
        exclude_items,
        None,
    );
    x_targets.extend(collect_object_axis_targets(
        state,
        doc,
        doc_store,
        GuideOrientation::Vertical,
        exclude_layer_id,
        exclude_items,
    ));
    let mut y_targets = collect_axis_targets_excluding(
        state,
        doc,
        GuideOrientation::Horizontal,
        exclude_layer_id,
        exclude_items,
        None,
    );
    y_targets.extend(collect_object_axis_targets(
        state,
        doc,
        doc_store,
        GuideOrientation::Horizontal,
        exclude_layer_id,
        exclude_items,
    ));

    let (snap_dx, snap_line_x) = snap_axis_anchors(
        &x_anchors,
        &x_targets,
        grid_step,
        tol_px,
        GuideOrientation::Vertical,
    );
    let (snap_dy, snap_line_y) = snap_axis_anchors(
        &y_anchors,
        &y_targets,
        grid_step,
        tol_px,
        GuideOrientation::Horizontal,
    );

    let mut lines = Vec::new();
    if let Some(l) = snap_line_x {
        lines.push(l);
    }
    if let Some(l) = snap_line_y {
        lines.push(l);
    }
    (snap_dx, snap_dy, lines)
}

/// Computes floating-point snap `(dx, dy)` and active Smart Guides for a single dragged point
/// (e.g., Transform Pivot/Corner/Edge or a PathSelect Node), snapping to canvas edges/center,
/// guides, layer & vector object edges/centers, optional peer coordinates, and pixel grid.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_point_snap_f32(
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    pt: [f32; 2],
    exclude_layer_id: Option<LayerId>,
    exclude_items: &[(LayerId, editor_protocol::VectorItemId)],
    extra_x: &[f32],
    extra_y: &[f32],
    pt_per_px: f32,
    alt_down: bool,
) -> (f32, f32, Vec<ActiveSnapLine>) {
    if !state.snap_enabled || alt_down {
        return (0.0, 0.0, Vec::new());
    }
    let tol_px = (f32::from(state.snap_tolerance_pt.max(2)) / pt_per_px.max(1e-4)).max(1.0);
    let grid_step = if state.snap_to_grid && state.show_grid {
        Some(effective_grid_snap_step(state, pt_per_px))
    } else {
        None
    };

    let mut x_targets = collect_axis_targets_excluding(
        state,
        doc,
        GuideOrientation::Vertical,
        exclude_layer_id,
        exclude_items,
        None,
    );
    x_targets.extend(collect_object_axis_targets(
        state,
        doc,
        doc_store,
        GuideOrientation::Vertical,
        exclude_layer_id,
        exclude_items,
    ));
    for &ex in extra_x {
        x_targets.push((ex, SnapKind::LayerEdge));
    }

    let mut y_targets = collect_axis_targets_excluding(
        state,
        doc,
        GuideOrientation::Horizontal,
        exclude_layer_id,
        exclude_items,
        None,
    );
    y_targets.extend(collect_object_axis_targets(
        state,
        doc,
        doc_store,
        GuideOrientation::Horizontal,
        exclude_layer_id,
        exclude_items,
    ));
    for &ey in extra_y {
        y_targets.push((ey, SnapKind::LayerEdge));
    }

    let (snap_dx, snap_line_x) = snap_axis_anchors(
        &[pt[0]],
        &x_targets,
        grid_step,
        tol_px,
        GuideOrientation::Vertical,
    );
    let (snap_dy, snap_line_y) = snap_axis_anchors(
        &[pt[1]],
        &y_targets,
        grid_step,
        tol_px,
        GuideOrientation::Horizontal,
    );

    let mut lines = Vec::new();
    if let Some(l) = snap_line_x {
        lines.push(l);
    }
    if let Some(l) = snap_line_y {
        lines.push(l);
    }
    (snap_dx, snap_dy, lines)
}

/// Computes Figma-style Smart Distance Guides (`XX px`) from a moving rect `[x0, y0, x1, y1]`
/// to the nearest overlapping visible peer layer or vector object horizontally and vertically.
pub(crate) fn compute_distance_guides(
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    rect: [f32; 4],
    exclude_layer_id: Option<LayerId>,
    exclude_items: &[(LayerId, editor_protocol::VectorItemId)],
) -> Vec<ActiveDistanceGuide> {
    let mut peers: Vec<[f32; 4]> = Vec::new();
    for l in &doc.layers {
        if !l.visible
            || Some(l.id) == exclude_layer_id
            || exclude_items.iter().any(|(lid, _)| *lid == l.id)
        {
            continue;
        }
        if l.kind != editor_protocol::LayerKind::Vector
            && let Some([lx0, ly0, lx1, ly1]) = l.bounds_px
        {
            peers.push([lx0 as f32, ly0 as f32, lx1 as f32, ly1 as f32]);
        }
    }
    if let Ok(guard) = doc_store.read()
        && let Some(real_doc) = guard.get(doc.id)
    {
        for layer in &real_doc.layers {
            if !layer.meta.visible || Some(layer.meta.id) == exclude_layer_id {
                continue;
            }
            let Some(vdata) = layer.vector_data() else {
                continue;
            };
            let ox = layer.meta.offset_x as f32;
            let oy = layer.meta.offset_y as f32;
            for item in &vdata.items {
                if !item.visible || exclude_items.contains(&(layer.meta.id, item.id)) {
                    continue;
                }
                if let Some([ix0, iy0, ix1, iy1]) = editor_core::vector::vector_item_bounds(item) {
                    peers.push([ix0 + ox, iy0 + oy, ix1 + ox, iy1 + oy]);
                }
            }
        }
    }

    let [x0, y0, x1, y1] = rect;
    let mut best_h: Option<(f32, ActiveDistanceGuide)> = None;
    let mut best_v: Option<(f32, ActiveDistanceGuide)> = None;

    for [px0, py0, px1, py1] in peers {
        // Horizontal gap (vertical overlap required)
        let ov_y0 = y0.max(py0);
        let ov_y1 = y1.min(py1);
        if ov_y1 > ov_y0 {
            let mid_y = (ov_y0 + ov_y1) * 0.5;
            if x0 >= px1 {
                let gap = x0 - px1;
                if gap >= 2.0 && best_h.as_ref().is_none_or(|(d, _)| gap < *d) {
                    best_h = Some((
                        gap,
                        ActiveDistanceGuide {
                            start_px: [px1, mid_y],
                            end_px: [x0, mid_y],
                            distance_px: gap.round() as u32,
                        },
                    ));
                }
            } else if px0 >= x1 {
                let gap = px0 - x1;
                if gap >= 2.0 && best_h.as_ref().is_none_or(|(d, _)| gap < *d) {
                    best_h = Some((
                        gap,
                        ActiveDistanceGuide {
                            start_px: [x1, mid_y],
                            end_px: [px0, mid_y],
                            distance_px: gap.round() as u32,
                        },
                    ));
                }
            }
        }
        // Vertical gap (horizontal overlap required)
        let ov_x0 = x0.max(px0);
        let ov_x1 = x1.min(px1);
        if ov_x1 > ov_x0 {
            let mid_x = (ov_x0 + ov_x1) * 0.5;
            if y0 >= py1 {
                let gap = y0 - py1;
                if gap >= 2.0 && best_v.as_ref().is_none_or(|(d, _)| gap < *d) {
                    best_v = Some((
                        gap,
                        ActiveDistanceGuide {
                            start_px: [mid_x, py1],
                            end_px: [mid_x, y0],
                            distance_px: gap.round() as u32,
                        },
                    ));
                }
            } else if py0 >= y1 {
                let gap = py0 - y1;
                if gap >= 2.0 && best_v.as_ref().is_none_or(|(d, _)| gap < *d) {
                    best_v = Some((
                        gap,
                        ActiveDistanceGuide {
                            start_px: [mid_x, y1],
                            end_px: [mid_x, py0],
                            distance_px: gap.round() as u32,
                        },
                    ));
                }
            }
        }
    }

    let mut out = Vec::with_capacity(2);
    if let Some((_, g)) = best_h {
        out.push(g);
    }
    if let Some((_, g)) = best_v {
        out.push(g);
    }
    out
}

fn paint_distance_guides(
    painter: &egui::Painter,
    tf: ViewportTransform,
    guides: &[ActiveDistanceGuide],
) {
    let color = Color32::from_rgb(236, 72, 153);
    let stroke = Stroke::new(1.2, color);
    for g in guides {
        let a = Pos2::new(
            tf.image_rect.left() + g.start_px[0] * tf.effective_scale,
            tf.image_rect.top() + g.start_px[1] * tf.effective_scale,
        );
        let b = Pos2::new(
            tf.image_rect.left() + g.end_px[0] * tf.effective_scale,
            tf.image_rect.top() + g.end_px[1] * tf.effective_scale,
        );
        if a.distance(b) < 12.0 {
            continue;
        }
        painter.line_segment([a, b], stroke);
        let horiz = (a.y - b.y).abs() < (a.x - b.x).abs();
        if horiz {
            painter.line_segment(
                [Pos2::new(a.x, a.y - 4.0), Pos2::new(a.x, a.y + 4.0)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(b.x, b.y - 4.0), Pos2::new(b.x, b.y + 4.0)],
                stroke,
            );
        } else {
            painter.line_segment(
                [Pos2::new(a.x - 4.0, a.y), Pos2::new(a.x + 4.0, a.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(b.x - 4.0, b.y), Pos2::new(b.x + 4.0, b.y)],
                stroke,
            );
        }
        let mid = Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
        let text = format!("{} px", g.distance_px);
        let galley = painter.layout_no_wrap(text, egui::FontId::monospace(10.0), Color32::WHITE);
        let pill = Rect::from_center_size(mid, galley.size() + Vec2::new(8.0, 4.0));
        painter.rect_filled(pill, egui::CornerRadius::same(3), color);
        painter.galley(pill.min + Vec2::new(4.0, 2.0), galley, Color32::WHITE);
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_guide_snap(
    state: &EditorState,
    doc: &DocumentSummary,
    orientation: GuideOrientation,
    exclude_guide_id: Option<u64>,
    raw_px: f32,
    pt_per_px: f32,
    shift_down: bool,
    ctrl_down: bool,
) -> (f32, Option<ActiveSnapLine>) {
    if shift_down {
        return ((raw_px / 10.0).round() * 10.0, None);
    }
    if !state.snap_enabled || ctrl_down {
        return (raw_px.round(), None);
    }
    let tol_px = (f32::from(state.snap_tolerance_pt.max(2)) / pt_per_px.max(1e-4)).max(1.0);
    let grid_step = if state.snap_to_grid && state.show_grid {
        Some(effective_grid_snap_step(state, pt_per_px))
    } else {
        None
    };
    let targets = collect_axis_targets(state, doc, orientation, None, exclude_guide_id);
    let (delta, line) = snap_axis_anchors(&[raw_px], &targets, grid_step, tol_px, orientation);
    if let Some(l) = line {
        (l.position_px, Some(l))
    } else {
        ((raw_px + delta).round(), None)
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_canvas_input(
    ui: &Ui,
    resp: &egui::Response,
    avail: Rect,
    canvas_area: Rect,
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    pipeline: &mut CanvasPipelineState,
    zoom: &mut f32,
    pan: &mut Vec2,
    fit_requested: &mut bool,
    move_drag: &mut Option<MoveLayerDragState>,
    guide_drag: &mut Option<GuideDragState>,
    selection_drag: &mut Option<SelectionDragState>,
    selection_opts: SelectionToolOptions,
    paint_opts: &mut PaintToolOptions,
    brush_canvas: &mut BrushCanvasState,
    fill_opts: &FillToolOptions,
    gradient_opts: &GradientToolOptions,
    gradient_draft: &mut Option<GradientDraftState>,
    liquify_opts: LiquifyToolOptions,
    liquify_drag: &mut Option<LiquifyDragState>,
    crop_tool: &mut CropToolState,
    shape_opts: &ShapeToolOptions,
    pen_draft: &mut PenDraftState,
    text_opts: &TextToolOptions,
    transform_session: &mut Option<TransformSession>,
    vector_canvas: &mut VectorCanvasState,
    has_mask_view: bool,
    has_modal: bool,
    next_gesture_seq: &mut u64,
    ppp: f32,
) -> (Vec<EditorUiIntent>, Option<u64>, bool) {
    let mut intents = Vec::new();

    // Clear optimistic selection-move hold as soon as EditorCore commits the new selection revision.
    if let Some(SelectionDragState::PendingMoveCommit { base_revision, .. }) = *selection_drag
        && doc.selection.map(|s| s.revision) != Some(base_revision)
    {
        *selection_drag = None;
    }

    if *fit_requested {
        *zoom = compute_editor_fit_zoom(canvas_area, doc.width, doc.height, ppp);
        *pan = Vec2::ZERO;
        *fit_requested = false;
    }

    // Never override cursor icons or process canvas interactions while any modal, dropdown menu,
    // context menu, or popover is open above the canvas.
    if has_modal {
        return (intents, None, false);
    }

    // FPS-independent scroll wheel & pinch cursor-centered zoom
    let space_down = ui.input(|i| i.key_down(Key::Space));
    let ctrl_down = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
    let shift_down = ui.input(|i| i.modifiers.shift);
    let alt_down = ui.input(|i| i.modifiers.alt);
    if resp.hovered() {
        let (raw_scroll_y, pinch_delta) = ui.input(|i| (raw_wheel_scroll_y(i), i.zoom_delta()));
        if let Some(factor) = compute_scroll_zoom_factor(raw_scroll_y, pinch_delta) {
            let old_zoom = *zoom;
            let new_zoom = (old_zoom * factor).clamp(0.05, 64.0);
            if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
                let rel = pointer - (canvas_area.center() + *pan);
                let ratio = new_zoom / old_zoom;
                *pan += rel * (1.0 - ratio);
            }
            *zoom = new_zoom;
        }
    }

    // Krita/Photoshop-style universal pan:
    // - Middle-mouse drag always pans in any tool (even mid-Poly/Magnetic Lasso).
    // - Space + primary drag pans in every tool EXCEPT while actively dragging a
    //   Marquee Create rect/ellipse (where Space repositions the in-flight marquee).
    let space_pan_active =
        space_down && !matches!(selection_drag, Some(SelectionDragState::Create { .. }));
    let pan_drag = resp.dragged_by(PointerButton::Middle)
        || (resp.dragged_by(PointerButton::Primary)
            && (state.active_tool == EditorTool::Hand || space_pan_active));
    if pan_drag {
        *pan += resp.drag_delta();
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if resp.hovered() && (state.active_tool == EditorTool::Hand || space_pan_active) {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    // Clear stale keyboard focus from sidebar buttons/combos when clicking the canvas
    if (resp.clicked() || resp.drag_started())
        && let Some(focused_id) = ui.memory(|m| m.focused())
    {
        ui.memory_mut(|m| m.surrender_focus(focused_id));
    }

    let tf = editor_viewport_transform(canvas_area, doc.width, doc.height, *zoom, *pan, ppp);
    let pt_per_px = ((*zoom) / ppp.clamp(0.5, 4.0)).max(1e-4);

    let top_ruler_rect = Rect::from_min_max(
        Pos2::new(avail.left() + RULER_THICKNESS, avail.top()),
        Pos2::new(avail.right(), avail.top() + RULER_THICKNESS),
    );
    let left_ruler_rect = Rect::from_min_max(
        Pos2::new(avail.left(), avail.top() + RULER_THICKNESS),
        Pos2::new(avail.left() + RULER_THICKNESS, avail.bottom()),
    );

    // Interactive Guide creation (drag from rulers) and repositioning (drag existing guide)
    if !space_down {
        if resp.drag_started_by(PointerButton::Primary)
            && let Some(press_pos) = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos())
        {
            if state.show_rulers && top_ruler_rect.contains(press_pos) {
                let img_pt = tf.screen_to_image_px(press_pos);
                *guide_drag = Some(GuideDragState {
                    guide_id: None,
                    orientation: GuideOrientation::Horizontal,
                    position_px: img_pt.y.round(),
                    inside_canvas: false,
                    active_snap: None,
                });
            } else if state.show_rulers && left_ruler_rect.contains(press_pos) {
                let img_pt = tf.screen_to_image_px(press_pos);
                *guide_drag = Some(GuideDragState {
                    guide_id: None,
                    orientation: GuideOrientation::Vertical,
                    position_px: img_pt.x.round(),
                    inside_canvas: false,
                    active_snap: None,
                });
            } else if state.show_guides
                && !state.guides_locked
                && state.active_tool == EditorTool::Move
                && let Some((gid, orient)) = hit_test_guide(press_pos, canvas_area, doc, tf)
            {
                let cur_pos = doc
                    .guides
                    .iter()
                    .find(|g| g.id == gid)
                    .map(|g| g.position_px)
                    .unwrap_or(0.0);
                *guide_drag = Some(GuideDragState {
                    guide_id: Some(gid),
                    orientation: orient,
                    position_px: cur_pos,
                    inside_canvas: true,
                    active_snap: None,
                });
            }
        }

        if let Some(gd) = guide_drag.as_mut() {
            if let Some(pos) = ui
                .input(|i| i.pointer.interact_pos())
                .or_else(|| resp.interact_pointer_pos())
            {
                let img_pt = tf.screen_to_image_px(pos);
                let (raw_px, inside) = match gd.orientation {
                    GuideOrientation::Horizontal => (
                        img_pt.y,
                        pos.y >= canvas_area.top() && pos.y <= canvas_area.bottom(),
                    ),
                    GuideOrientation::Vertical => (
                        img_pt.x,
                        pos.x >= canvas_area.left() && pos.x <= canvas_area.right(),
                    ),
                };
                let (snapped_px, snap_line) = compute_guide_snap(
                    state,
                    doc,
                    gd.orientation,
                    gd.guide_id,
                    raw_px,
                    pt_per_px,
                    shift_down,
                    ctrl_down,
                );
                gd.position_px = snapped_px;
                gd.inside_canvas = inside;
                gd.active_snap = if inside { snap_line } else { None };
            }
            ui.ctx().set_cursor_icon(match gd.orientation {
                GuideOrientation::Horizontal => CursorIcon::ResizeVertical,
                GuideOrientation::Vertical => CursorIcon::ResizeHorizontal,
            });
            if resp.drag_stopped_by(PointerButton::Primary)
                || !ui.input(|i| i.pointer.primary_down())
            {
                let finished = guide_drag.take().unwrap();
                if finished.inside_canvas {
                    if let Some(gid) = finished.guide_id {
                        intents.push(EditorUiIntent::Command(EditorCommand::MoveGuide {
                            guide_id: gid,
                            position_px: finished.position_px,
                        }));
                    } else {
                        if !state.show_guides {
                            intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides));
                        }
                        intents.push(EditorUiIntent::Command(EditorCommand::AddGuide {
                            orientation: finished.orientation,
                            position_px: finished.position_px,
                        }));
                    }
                } else if let Some(gid) = finished.guide_id {
                    intents.push(EditorUiIntent::Command(EditorCommand::RemoveGuide {
                        guide_id: gid,
                    }));
                }
            }
        }
    } else if !ui.input(|i| i.pointer.primary_down()) {
        *guide_drag = None;
    }

    // Hover feedback for rulers and existing guides when not actively dragging
    let mut hovered_guide_id = None;
    if resp.hovered()
        && guide_drag.is_none()
        && move_drag.is_none()
        && !space_down
        && let Some(hpos) = ui.input(|i| i.pointer.hover_pos())
    {
        if state.show_rulers && top_ruler_rect.contains(hpos) {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        } else if state.show_rulers && left_ruler_rect.contains(hpos) {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        } else if state.show_guides
            && !state.guides_locked
            && state.active_tool == EditorTool::Move
            && let Some((gid, orient)) = hit_test_guide(hpos, canvas_area, doc, tf)
        {
            hovered_guide_id = Some(gid);
            ui.ctx().set_cursor_icon(match orient {
                GuideOrientation::Horizontal => CursorIcon::ResizeVertical,
                GuideOrientation::Vertical => CursorIcon::ResizeHorizontal,
            });
        }
    }

    // Active Transform Session takes exclusive priority over ALL underlying canvas tools
    // (Selection, Marquee, Lasso, Magic Wand, Move, Brush, Eraser, Eyedropper, Crop, Vector, Text)
    // so dragging transform handles or clicking outside to rotate can NEVER modify/clear the
    // selection or paint strokes underneath.
    if transform_session.is_some() && guide_drag.is_none() {
        *move_drag = None;
        *selection_drag = None;
        crop_tool.drag = None;
        let _ = handle_vector_and_transform_input(
            ui,
            resp,
            canvas_area,
            state,
            doc,
            doc_store,
            &tf,
            space_down,
            ctrl_down,
            shift_down,
            alt_down,
            has_modal,
            false,
            shape_opts,
            pen_draft,
            transform_session,
            vector_canvas,
            next_gesture_seq,
            &mut intents,
        );
        return (intents, hovered_guide_id, false);
    }

    // Select absorbs the legacy Move behavior: dragging a selected layer-object, selected
    // pixels, or an unlinked mask moves that target. Vector child objects are handled by the
    // vector overlay through TransformObjects.
    let selected_single_layer_id = if state.active_tool == EditorTool::ObjectSelect
        && vector_canvas.selected_objects.len() == 1
        && let Some(editor_protocol::EditorObjectRef::Layer { layer_id }) =
            vector_canvas.selected_objects.first()
    {
        Some(*layer_id)
    } else {
        None
    };
    let drag_target_layer_id = selected_single_layer_id.or(doc.active_layer_id);
    let active_layer_for_move =
        drag_target_layer_id.and_then(|aid| doc.layers.iter().find(|l| l.id == aid));
    let object_select_layer_drag = state.active_tool == EditorTool::ObjectSelect
        && active_layer_for_move.is_some_and(|layer| {
            let moving_unlinked_mask = doc.active_edit_target == LayerEditTarget::Mask
                && layer.has_mask
                && !layer.mask_linked;
            let has_sel = doc.selection.is_some();
            let single_layer_selected = selected_single_layer_id == Some(layer.id);
            !layer.locked
                && (moving_unlinked_mask
                    || (has_sel && layer.kind == editor_protocol::LayerKind::Raster)
                    || single_layer_selected)
        });
    if (state.active_tool == EditorTool::Move || object_select_layer_drag)
        && !space_down
        && guide_drag.is_none()
    {
        let layer_drag_origin = ui
            .input(|i| i.pointer.press_origin())
            .or_else(|| resp.interact_pointer_pos());
        if resp.drag_started_by(PointerButton::Primary)
            && layer_drag_origin.is_none_or(|p| canvas_area.contains(p))
            && let Some(aid) = drag_target_layer_id
            && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
            && !layer.locked
        {
            let moving_unlinked_mask = doc.active_edit_target == LayerEditTarget::Mask
                && layer.has_mask
                && !layer.mask_linked;
            let has_sel = doc.selection.is_some();
            if moving_unlinked_mask {
                *next_gesture_seq += 1;
                *move_drag = Some(MoveLayerDragState {
                    layer_id: layer.id,
                    start_offset_x: layer.mask_offset_x,
                    start_offset_y: layer.mask_offset_y,
                    base_bounds_px: None,
                    accum_dx: 0.0,
                    accum_dy: 0.0,
                    last_sent_x: layer.mask_offset_x,
                    last_sent_y: layer.mask_offset_y,
                    gesture_id: format!("move-mask-{}", *next_gesture_seq),
                    active_snaps: Vec::new(),
                    moving_selection: false,
                    moving_mask: true,
                });
            } else if !has_sel
                || (layer.visible && layer.kind == editor_protocol::LayerKind::Raster)
            {
                *next_gesture_seq += 1;
                if has_sel {
                    *move_drag = Some(MoveLayerDragState {
                        layer_id: layer.id,
                        start_offset_x: 0,
                        start_offset_y: 0,
                        base_bounds_px: doc.selection.map(|s| s.bounds_px),
                        accum_dx: 0.0,
                        accum_dy: 0.0,
                        last_sent_x: 0,
                        last_sent_y: 0,
                        gesture_id: format!("move-sel-{}", *next_gesture_seq),
                        active_snaps: Vec::new(),
                        moving_selection: true,
                        moving_mask: false,
                    });
                } else {
                    *move_drag = Some(MoveLayerDragState {
                        layer_id: layer.id,
                        start_offset_x: layer.offset_x,
                        start_offset_y: layer.offset_y,
                        base_bounds_px: layer.bounds_px,
                        accum_dx: 0.0,
                        accum_dy: 0.0,
                        last_sent_x: layer.offset_x,
                        last_sent_y: layer.offset_y,
                        gesture_id: format!("move-{}", *next_gesture_seq),
                        active_snaps: Vec::new(),
                        moving_selection: false,
                        moving_mask: false,
                    });
                }
            }
        }
        if resp.dragged_by(PointerButton::Primary)
            && let Some(drag) = move_drag.as_mut()
        {
            let delta = resp.drag_delta();
            drag.accum_dx += delta.x / pt_per_px;
            drag.accum_dy += delta.y / pt_per_px;
            let raw_x = drag
                .start_offset_x
                .saturating_add(drag.accum_dx.round() as i32);
            let raw_y = drag
                .start_offset_y
                .saturating_add(drag.accum_dy.round() as i32);
            let (nx, ny, snaps) = if ctrl_down {
                (raw_x, raw_y, Vec::new())
            } else {
                compute_layer_snap(
                    state,
                    doc,
                    drag.layer_id,
                    drag.start_offset_x,
                    drag.start_offset_y,
                    drag.base_bounds_px,
                    raw_x,
                    raw_y,
                    pt_per_px,
                )
            };
            drag.active_snaps = snaps;
            if nx != drag.last_sent_x || ny != drag.last_sent_y {
                let step_dx = nx.saturating_sub(drag.last_sent_x);
                let step_dy = ny.saturating_sub(drag.last_sent_y);
                drag.last_sent_x = nx;
                drag.last_sent_y = ny;
                if drag.moving_mask {
                    intents.push(EditorUiIntent::Command(EditorCommand::MoveLayerMask {
                        layer_id: drag.layer_id,
                        offset_x: nx,
                        offset_y: ny,
                        gesture_id: Some(drag.gesture_id.clone()),
                    }));
                } else if drag.moving_selection {
                    intents.push(EditorUiIntent::Command(EditorCommand::MoveSelectedPixels {
                        dx: step_dx,
                        dy: step_dy,
                        gesture_id: Some(drag.gesture_id.clone()),
                    }));
                } else {
                    intents.push(EditorUiIntent::Command(EditorCommand::MoveLayer {
                        layer_id: drag.layer_id,
                        offset_x: nx,
                        offset_y: ny,
                        gesture_id: Some(drag.gesture_id.clone()),
                    }));
                }
            }
        }
        if resp.drag_stopped_by(PointerButton::Primary) || !ui.input(|i| i.pointer.primary_down()) {
            *move_drag = None;
        }
    } else if !ui.input(|i| i.pointer.primary_down()) {
        *move_drag = None;
    }

    if state.active_tool == EditorTool::Zoom && resp.clicked() {
        let alt = ui.input(|i| i.modifiers.alt);
        if alt {
            intents.push(EditorUiIntent::ZoomOut);
        } else {
            intents.push(EditorUiIntent::ZoomIn);
        }
    }

    // Universal Photoshop-style Move Selection Outline (drag inside active selection in Replace mode)
    // shared across ALL Selection Tools (Marquee, Lasso, PolyLasso, MagneticLasso, Magic Wand).
    let is_selection_tool = matches!(
        state.active_tool,
        EditorTool::SelectRect
            | EditorTool::SelectEllipse
            | EditorTool::SelectLasso
            | EditorTool::SelectPolyLasso
            | EditorTool::SelectMagneticLasso
            | EditorTool::SelectMagicWand
    );
    let mut handling_move_selection = false;
    let mut hovering_move_selection = false;
    if is_selection_tool && guide_drag.is_none() {
        let hit_selection = |img_pt: Vec2| -> bool {
            if doc.selection.is_none() {
                return false;
            }
            let ix = img_pt.x.floor() as i32;
            let iy = img_pt.y.floor() as i32;
            doc_store
                .read()
                .ok()
                .and_then(|s| {
                    s.get(doc.id)
                        .and_then(|d| d.selection().map(|m| m.alpha_at(ix, iy) > 0))
                })
                .unwrap_or(false)
        };
        let effective_sel_mode = if shift_down && alt_down {
            SelectionMode::Intersect
        } else if shift_down {
            SelectionMode::Add
        } else if alt_down {
            SelectionMode::Subtract
        } else {
            selection_opts.mode
        };
        let idle_for_move = matches!(
            selection_drag,
            None | Some(SelectionDragState::PendingMoveCommit { .. })
        );

        if idle_for_move
            && !space_down
            && effective_sel_mode == SelectionMode::Replace
            && let Some(hpos) = ui.input(|i| i.pointer.hover_pos())
            && canvas_area.contains(hpos)
            && hit_selection(tf.screen_to_image_px(hpos))
        {
            hovering_move_selection = true;
            ui.ctx().set_cursor_icon(CursorIcon::Move);
        }

        if idle_for_move
            && resp.drag_started_by(PointerButton::Primary)
            && !space_down
            && effective_sel_mode == SelectionMode::Replace
            && let Some(press_pos) = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos())
            && canvas_area.contains(press_pos)
        {
            let img_pt = tf.screen_to_image_px(press_pos);
            if hit_selection(img_pt) {
                *selection_drag = Some(SelectionDragState::MoveSelection {
                    start_px: img_pt,
                    dx: 0,
                    dy: 0,
                });
            }
        }

        if let Some(SelectionDragState::MoveSelection { start_px, dx, dy }) =
            selection_drag.as_mut()
        {
            handling_move_selection = true;
            if let Some(pos) = ui
                .input(|i| i.pointer.interact_pos())
                .or_else(|| resp.interact_pointer_pos())
            {
                let img_pt = tf.screen_to_image_px(pos);
                *dx = (img_pt.x - start_px.x).round() as i32;
                *dy = (img_pt.y - start_px.y).round() as i32;
            }
            ui.ctx().set_cursor_icon(CursorIcon::Move);
            if resp.drag_stopped_by(PointerButton::Primary)
                || !ui.input(|i| i.pointer.primary_down())
            {
                let (fdx, fdy) = (*dx, *dy);
                if fdx != 0 || fdy != 0 {
                    intents.push(EditorUiIntent::Command(EditorCommand::OffsetSelection {
                        dx: fdx,
                        dy: fdy,
                    }));
                    *selection_drag = Some(SelectionDragState::PendingMoveCommit {
                        dx: fdx,
                        dy: fdy,
                        base_revision: doc.selection.map(|s| s.revision).unwrap_or(0),
                    });
                    ui.ctx().request_repaint();
                } else {
                    *selection_drag = None;
                }
            }
        }
    }

    // Interactive Marquee Selection (SelectRect / SelectEllipse)
    let is_marquee_tool = matches!(
        state.active_tool,
        EditorTool::SelectRect | EditorTool::SelectEllipse
    );
    if !handling_move_selection && is_marquee_tool && guide_drag.is_none() {
        if selection_drag.is_none()
            && !space_down
            && !hovering_move_selection
            && let Some(hpos) = ui.input(|i| i.pointer.hover_pos())
            && canvas_area.contains(hpos)
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }

        if resp.drag_started_by(PointerButton::Primary)
            && !space_down
            && let Some(press_pos) = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos())
            && canvas_area.contains(press_pos)
        {
            let img_pt = tf.screen_to_image_px(press_pos);
            let effective_mode = if shift_down && alt_down {
                SelectionMode::Intersect
            } else if shift_down {
                SelectionMode::Add
            } else if alt_down {
                SelectionMode::Subtract
            } else {
                selection_opts.mode
            };
            *selection_drag = Some(SelectionDragState::Create {
                tool: state.active_tool,
                anchor_px: img_pt,
                current_px: img_pt,
                effective_mode,
                feather_px: selection_opts.feather_px,
                anti_alias: selection_opts.anti_alias,
                space_last_px: None,
            });
        }

        if matches!(
            selection_drag,
            Some(SelectionDragState::Create { .. } | SelectionDragState::MoveSelection { .. })
        ) && let Some(drag) = selection_drag.as_mut()
        {
            if let Some(pos) = ui
                .input(|i| i.pointer.interact_pos())
                .or_else(|| resp.interact_pointer_pos())
            {
                let img_pt = tf.screen_to_image_px(pos);
                match drag {
                    SelectionDragState::Create {
                        anchor_px,
                        current_px,
                        space_last_px,
                        ..
                    } => {
                        if space_down {
                            if let Some(prev) = *space_last_px {
                                let delta = img_pt - prev;
                                *anchor_px += delta;
                                *current_px += delta;
                            }
                            *space_last_px = Some(img_pt);
                        } else {
                            *space_last_px = None;
                            *current_px = img_pt;
                        }
                        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    }
                    SelectionDragState::MoveSelection { start_px, dx, dy } => {
                        *dx = (img_pt.x - start_px.x).round() as i32;
                        *dy = (img_pt.y - start_px.y).round() as i32;
                        ui.ctx().set_cursor_icon(CursorIcon::Move);
                    }
                    _ => {}
                }
            }
            if resp.drag_stopped_by(PointerButton::Primary)
                || !ui.input(|i| i.pointer.primary_down())
            {
                let finished = selection_drag.take().unwrap();
                match finished {
                    SelectionDragState::Create {
                        tool,
                        effective_mode,
                        feather_px,
                        anti_alias,
                        ..
                    } => {
                        if let Some(rect) = finished.preview_rect(shift_down, alt_down) {
                            if rect[2] > rect[0] && rect[3] > rect[1] {
                                let cmd = match tool {
                                    EditorTool::SelectEllipse => EditorCommand::SelectEllipse {
                                        rect,
                                        mode: effective_mode,
                                        feather_px,
                                        anti_alias,
                                    },
                                    _ => EditorCommand::SelectRect {
                                        rect,
                                        mode: effective_mode,
                                        feather_px,
                                    },
                                };
                                intents.push(EditorUiIntent::Command(cmd));
                            } else if effective_mode == SelectionMode::Replace
                                && doc.selection.is_some()
                            {
                                intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
                            }
                        }
                    }
                    SelectionDragState::MoveSelection { dx, dy, .. } if dx != 0 || dy != 0 => {
                        intents.push(EditorUiIntent::Command(EditorCommand::OffsetSelection {
                            dx,
                            dy,
                        }));
                        *selection_drag = Some(SelectionDragState::PendingMoveCommit {
                            dx,
                            dy,
                            base_revision: doc.selection.map(|s| s.revision).unwrap_or(0),
                        });
                        ui.ctx().request_repaint();
                    }
                    _ => {}
                }
            }
        } else if resp.clicked_by(PointerButton::Primary)
            && !space_down
            && !shift_down
            && !alt_down
            && selection_opts.mode == SelectionMode::Replace
            && doc.selection.is_some()
            && resp
                .interact_pointer_pos()
                .is_some_and(|p| canvas_area.contains(p))
        {
            intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
        }
    } else if !handling_move_selection
        && state.active_tool == EditorTool::SelectLasso
        && guide_drag.is_none()
    {
        // Drop any incompatible drag state from another tool
        if !matches!(
            selection_drag,
            None | Some(
                SelectionDragState::Lasso { .. } | SelectionDragState::PendingMoveCommit { .. }
            )
        ) {
            *selection_drag = None;
        }
        if !space_down
            && !hovering_move_selection
            && ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| canvas_area.contains(p))
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) && selection_drag.is_some() {
            *selection_drag = None;
        }
        if resp.drag_started_by(PointerButton::Primary)
            && !space_down
            && let Some(press_pos) = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos())
            && canvas_area.contains(press_pos)
        {
            let img_pt = tf.screen_to_image_px(press_pos);
            let effective_mode = if shift_down && alt_down {
                SelectionMode::Intersect
            } else if shift_down {
                SelectionMode::Add
            } else if alt_down {
                SelectionMode::Subtract
            } else {
                selection_opts.mode
            };
            *selection_drag = Some(SelectionDragState::Lasso {
                points: vec![[img_pt.x, img_pt.y]],
                effective_mode,
                feather_px: selection_opts.feather_px,
                anti_alias: selection_opts.anti_alias,
            });
        }
        if let Some(SelectionDragState::Lasso { points, .. }) = selection_drag.as_mut() {
            if let Some(pos) = ui
                .input(|i| i.pointer.interact_pos())
                .or_else(|| resp.interact_pointer_pos())
            {
                let img_pt = tf.screen_to_image_px(pos);
                let min_step = (2.0 / tf.effective_scale.max(0.05)).clamp(1.0, 6.0);
                let should_push = points.last().is_none_or(|&last| {
                    let dx = img_pt.x - last[0];
                    let dy = img_pt.y - last[1];
                    dx * dx + dy * dy >= min_step * min_step
                });
                if should_push {
                    points.push([img_pt.x, img_pt.y]);
                }
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
            if (resp.drag_stopped_by(PointerButton::Primary)
                || !ui.input(|i| i.pointer.primary_down()))
                && let Some(SelectionDragState::Lasso {
                    points,
                    effective_mode,
                    feather_px,
                    anti_alias,
                }) = selection_drag.take()
            {
                if points.len() >= 3 {
                    intents.push(EditorUiIntent::Command(EditorCommand::SelectPolygon {
                        points,
                        mode: effective_mode,
                        feather_px,
                        anti_alias,
                    }));
                } else if effective_mode == SelectionMode::Replace && doc.selection.is_some() {
                    intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
                }
            }
        } else if resp.clicked_by(PointerButton::Primary)
            && !space_down
            && !shift_down
            && !alt_down
            && selection_opts.mode == SelectionMode::Replace
            && doc.selection.is_some()
            && resp
                .interact_pointer_pos()
                .is_some_and(|p| canvas_area.contains(p))
        {
            intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
        }
    } else if !handling_move_selection
        && state.active_tool == EditorTool::SelectPolyLasso
        && guide_drag.is_none()
    {
        if !matches!(
            selection_drag,
            None | Some(
                SelectionDragState::PolyLasso { .. } | SelectionDragState::PendingMoveCommit { .. }
            )
        ) {
            *selection_drag = None;
        }
        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        if !space_down
            && !hovering_move_selection
            && hover_pos.is_some_and(|p| canvas_area.contains(p))
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let now = ui.input(|i| i.time);
        let esc_pressed = ui.input(|i| i.key_pressed(Key::Escape));
        let enter_pressed = ui.input(|i| i.key_pressed(Key::Enter));
        let pop_pressed = ui.input(|i| i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete));

        if esc_pressed && selection_drag.is_some() {
            *selection_drag = None;
        } else if pop_pressed
            && let Some(SelectionDragState::PolyLasso { points, .. }) = selection_drag.as_mut()
        {
            points.pop();
            if points.is_empty() {
                *selection_drag = None;
            }
        } else if enter_pressed
            && let Some(SelectionDragState::PolyLasso {
                points,
                effective_mode,
                feather_px,
                anti_alias,
                ..
            }) = selection_drag.take()
        {
            if points.len() >= 3 {
                intents.push(EditorUiIntent::Command(EditorCommand::SelectPolygon {
                    points,
                    mode: effective_mode,
                    feather_px,
                    anti_alias,
                }));
            }
        } else {
            if let Some(SelectionDragState::PolyLasso {
                points, cursor_px, ..
            }) = selection_drag.as_mut()
                && let Some(hpos) = hover_pos
            {
                let raw = tf.screen_to_image_px(hpos);
                let mut pt = [raw.x, raw.y];
                if shift_down && let Some(&last) = points.last() {
                    pt = snap_angle_45(last, pt);
                }
                *cursor_px = pt;
            }

            if resp.clicked_by(PointerButton::Primary)
                && !space_down
                && let Some(click_pos) = resp
                    .interact_pointer_pos()
                    .or(hover_pos)
                    .filter(|p| canvas_area.contains(*p))
            {
                let raw = tf.screen_to_image_px(click_pos);
                let mut pt = [raw.x, raw.y];
                if let Some(SelectionDragState::PolyLasso {
                    points,
                    cursor_px,
                    effective_mode,
                    feather_px,
                    anti_alias,
                    last_click_time,
                }) = selection_drag.as_mut()
                {
                    if shift_down && let Some(&last) = points.last() {
                        pt = snap_angle_45(last, pt);
                    }
                    let first_screen = img_to_screen(tf, points[0]);
                    let near_first = points.len() >= 3 && click_pos.distance(first_screen) <= 9.0;
                    let is_dbl = (now - *last_click_time) <= 0.32;
                    if near_first || (is_dbl && points.len() >= 3) {
                        let pts = std::mem::take(points);
                        let mode = *effective_mode;
                        let feather = *feather_px;
                        let aa = *anti_alias;
                        *selection_drag = None;
                        intents.push(EditorUiIntent::Command(EditorCommand::SelectPolygon {
                            points: pts,
                            mode,
                            feather_px: feather,
                            anti_alias: aa,
                        }));
                    } else {
                        points.push(pt);
                        *cursor_px = pt;
                        *last_click_time = now;
                    }
                } else {
                    let effective_mode = if shift_down && alt_down {
                        SelectionMode::Intersect
                    } else if shift_down {
                        SelectionMode::Add
                    } else if alt_down {
                        SelectionMode::Subtract
                    } else {
                        selection_opts.mode
                    };
                    *selection_drag = Some(SelectionDragState::PolyLasso {
                        points: vec![pt],
                        cursor_px: pt,
                        effective_mode,
                        feather_px: selection_opts.feather_px,
                        anti_alias: selection_opts.anti_alias,
                        last_click_time: now,
                    });
                }
            }
        }
    } else if !handling_move_selection
        && state.active_tool == EditorTool::SelectMagneticLasso
        && guide_drag.is_none()
    {
        if !matches!(
            selection_drag,
            None | Some(
                SelectionDragState::MagneticLasso { .. }
                    | SelectionDragState::PendingMoveCommit { .. }
            )
        ) {
            *selection_drag = None;
        }
        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        if !space_down
            && !hovering_move_selection
            && hover_pos.is_some_and(|p| canvas_area.contains(p))
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let now = ui.input(|i| i.time);
        let esc_pressed = ui.input(|i| i.key_pressed(Key::Escape));
        let enter_pressed = ui.input(|i| i.key_pressed(Key::Enter));
        let pop_pressed = ui.input(|i| i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete));

        let snap_between = |from: [f32; 2], to: [f32; 2], straight: bool| -> Vec<[f32; 2]> {
            if straight {
                return vec![from, to];
            }
            doc_store
                .read()
                .ok()
                .and_then(|s| {
                    s.get(doc.id).map(|d| {
                        snap_magnetic_segment(
                            d,
                            from,
                            to,
                            selection_opts.magnetic_width_px,
                            selection_opts.magnetic_contrast_pct,
                            selection_opts.sample_all_layers,
                        )
                    })
                })
                .unwrap_or_else(|| vec![from, to])
        };

        if esc_pressed && selection_drag.is_some() {
            *selection_drag = None;
        } else if pop_pressed
            && let Some(SelectionDragState::MagneticLasso {
                anchors,
                committed_segments,
                preview_segment,
                ..
            }) = selection_drag.as_mut()
        {
            anchors.pop();
            committed_segments.pop();
            preview_segment.clear();
            if anchors.is_empty() {
                *selection_drag = None;
            }
        } else if enter_pressed
            && let Some(SelectionDragState::MagneticLasso {
                anchors,
                mut committed_segments,
                preview_segment,
                effective_mode,
                feather_px,
                anti_alias,
                ..
            }) = selection_drag.take()
        {
            if !preview_segment.is_empty() {
                committed_segments.push(preview_segment);
            }
            let closing = if let (Some(&first), Some(&last)) = (anchors.first(), anchors.last()) {
                snap_between(last, first, alt_down)
            } else {
                Vec::new()
            };
            let pts = flatten_magnetic_polygon(&committed_segments, &closing);
            if pts.len() >= 3 {
                intents.push(EditorUiIntent::Command(EditorCommand::SelectPolygon {
                    points: pts,
                    mode: effective_mode,
                    feather_px,
                    anti_alias,
                }));
            }
        } else {
            if let Some(SelectionDragState::MagneticLasso {
                anchors,
                committed_segments,
                preview_segment,
                cursor_px,
                last_snap_cursor,
                ..
            }) = selection_drag.as_mut()
                && let Some(hpos) = hover_pos
                && let Some(&last_anchor) = anchors.last()
            {
                let raw = tf.screen_to_image_px(hpos);
                let pt = [raw.x, raw.y];
                *cursor_px = pt;
                let moved2 =
                    (pt[0] - last_snap_cursor[0]).powi(2) + (pt[1] - last_snap_cursor[1]).powi(2);
                if moved2 >= 4.0 || preview_segment.is_empty() {
                    *preview_segment = snap_between(last_anchor, pt, alt_down);
                    *last_snap_cursor = pt;

                    // Automatic anchor placement based on Frequency (1..=100)
                    let freq = selection_opts.magnetic_frequency;
                    if freq > 0 && !alt_down {
                        let auto_dist = (130.0 - f32::from(freq)).max(20.0);
                        if polyline_length(preview_segment) >= auto_dist {
                            let seg = std::mem::take(preview_segment);
                            if let Some(&end_pt) = seg.last() {
                                committed_segments.push(seg);
                                anchors.push(end_pt);
                                *preview_segment = vec![end_pt];
                            }
                        }
                    }
                }
            }

            if resp.clicked_by(PointerButton::Primary)
                && !space_down
                && let Some(click_pos) = resp
                    .interact_pointer_pos()
                    .or(hover_pos)
                    .filter(|p| canvas_area.contains(*p))
            {
                let raw = tf.screen_to_image_px(click_pos);
                let pt = [raw.x, raw.y];
                if let Some(SelectionDragState::MagneticLasso {
                    anchors,
                    committed_segments,
                    preview_segment,
                    effective_mode,
                    feather_px,
                    anti_alias,
                    last_click_time,
                    ..
                }) = selection_drag.as_mut()
                {
                    let first_screen = img_to_screen(tf, anchors[0]);
                    let total_pts: usize = committed_segments.iter().map(Vec::len).sum::<usize>()
                        + preview_segment.len();
                    let near_first = total_pts >= 3 && click_pos.distance(first_screen) <= 9.0;
                    let is_dbl = (now - *last_click_time) <= 0.32;
                    if near_first || (is_dbl && total_pts >= 3) {
                        let first = anchors[0];
                        let last = anchors.last().copied().unwrap_or(first);
                        let mut segs = std::mem::take(committed_segments);
                        let closing = snap_between(last, first, alt_down);
                        let pts = flatten_magnetic_polygon(&segs, &closing);
                        segs.clear();
                        let mode = *effective_mode;
                        let feather = *feather_px;
                        let aa = *anti_alias;
                        *selection_drag = None;
                        if pts.len() >= 3 {
                            intents.push(EditorUiIntent::Command(EditorCommand::SelectPolygon {
                                points: pts,
                                mode,
                                feather_px: feather,
                                anti_alias: aa,
                            }));
                        }
                    } else {
                        let last = anchors.last().copied().unwrap_or(pt);
                        let seg = if preview_segment.len() >= 2 {
                            std::mem::take(preview_segment)
                        } else {
                            snap_between(last, pt, alt_down)
                        };
                        let end_pt = seg.last().copied().unwrap_or(pt);
                        committed_segments.push(seg);
                        anchors.push(end_pt);
                        *preview_segment = vec![end_pt];
                        *last_click_time = now;
                    }
                } else {
                    let effective_mode = if shift_down && alt_down {
                        SelectionMode::Intersect
                    } else if shift_down {
                        SelectionMode::Add
                    } else if alt_down {
                        SelectionMode::Subtract
                    } else {
                        selection_opts.mode
                    };
                    *selection_drag = Some(SelectionDragState::MagneticLasso {
                        anchors: vec![pt],
                        committed_segments: Vec::new(),
                        preview_segment: vec![pt],
                        cursor_px: pt,
                        effective_mode,
                        feather_px: selection_opts.feather_px,
                        anti_alias: selection_opts.anti_alias,
                        last_click_time: now,
                        last_snap_cursor: pt,
                    });
                }
            }
        }
    } else if !handling_move_selection
        && state.active_tool == EditorTool::SelectMagicWand
        && guide_drag.is_none()
    {
        if !matches!(
            selection_drag,
            None | Some(SelectionDragState::PendingMoveCommit { .. })
        ) {
            *selection_drag = None;
        }
        if !space_down
            && !hovering_move_selection
            && ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| canvas_area.contains(p))
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if resp.clicked_by(PointerButton::Primary)
            && !space_down
            && let Some(click_pos) = resp
                .interact_pointer_pos()
                .filter(|p| canvas_area.contains(*p))
        {
            let img_pt = tf.screen_to_image_px(click_pos);
            let effective_mode = if shift_down && alt_down {
                SelectionMode::Intersect
            } else if shift_down {
                SelectionMode::Add
            } else if alt_down {
                SelectionMode::Subtract
            } else {
                selection_opts.mode
            };
            intents.push(EditorUiIntent::Command(EditorCommand::SelectMagicWand {
                seed_px: [img_pt.x.floor() as i32, img_pt.y.floor() as i32],
                tolerance: selection_opts.wand_tolerance,
                contiguous: selection_opts.wand_contiguous,
                sample_all_layers: selection_opts.sample_all_layers,
                anti_alias: selection_opts.anti_alias,
                mode: effective_mode,
                feather_px: selection_opts.feather_px,
            }));
        }
    } else if !ui.input(|i| i.pointer.primary_down()) {
        *selection_drag = None;
    }

    // ── Brush / Eraser / Eyedropper interactive painting & sampling ─────────────
    let is_paint_tool = matches!(state.active_tool, EditorTool::Brush | EditorTool::Eraser);
    if brush_canvas.stroke_active && (brush_canvas.stroke_doc_id != Some(doc.id) || !is_paint_tool)
    {
        if let Some(old_doc_id) = brush_canvas.stroke_doc_id.take() {
            commit_live_brush_stroke(doc_store, old_doc_id);
        }
        brush_canvas.stroke_active = false;
        intents.push(EditorUiIntent::LiveStrokeCommitted);
    }
    if !is_paint_tool {
        brush_canvas.hud_resize_drag = None;
    }

    let mut suppress_context_menu =
        brush_canvas.hud_resize_drag.is_some() || brush_canvas.stroke_active;

    // Alt+Shift+Right-Click (Quick Color Popover) & Alt+Right-Drag (Size/Hardness HUD)
    if is_paint_tool && !brush_canvas.stroke_active && !has_modal && guide_drag.is_none() {
        if alt_down {
            suppress_context_menu = true;
        }
        let sec_pressed = ui.input(|i| i.pointer.secondary_pressed());
        let sec_down = ui.input(|i| i.pointer.secondary_down());
        if alt_down
            && shift_down
            && sec_pressed
            && resp.hovered()
            && let Some(pos) = ui
                .input(|i| {
                    i.pointer
                        .press_origin()
                        .or_else(|| i.pointer.interact_pos())
                })
                .filter(|p| canvas_area.contains(*p))
        {
            suppress_context_menu = true;
            intents.push(EditorUiIntent::ToggleQuickColorPopover {
                target: Some(ColorPickerTarget::Foreground),
                anchor: pos,
            });
        } else if alt_down
            && !shift_down
            && sec_pressed
            && resp.hovered()
            && let Some(pos) = ui
                .input(|i| {
                    i.pointer
                        .press_origin()
                        .or_else(|| i.pointer.interact_pos())
                })
                .filter(|p| canvas_area.contains(*p))
            && let Some(opts) = paint_opts.active_brush(state.active_tool)
        {
            suppress_context_menu = true;
            brush_canvas.hud_resize_drag = Some((pos, opts.size_px, opts.hardness));
        }

        if let Some((anchor, start_size, start_hard)) = brush_canvas.hud_resize_drag {
            suppress_context_menu = true;
            if sec_down {
                if let Some(cur_pos) =
                    ui.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()))
                    && let Some(opts) = paint_opts.active_brush_mut(state.active_tool)
                {
                    let dx = cur_pos.x - anchor.x;
                    let dy = cur_pos.y - anchor.y;
                    opts.size_px =
                        (start_size + dx * 0.5 / tf.effective_scale.max(0.25)).clamp(1.0, 2000.0);
                    opts.hardness = (start_hard - dy / 150.0).clamp(0.0, 1.0);
                }
            } else {
                brush_canvas.hud_resize_drag = None;
            }
        }
    }

    // Single-Source Live Brush / Eraser Stroke
    if is_paint_tool
        && !space_pan_active
        && !has_modal
        && guide_drag.is_none()
        && brush_canvas.hud_resize_drag.is_none()
    {
        if !brush_canvas.stroke_active {
            if !alt_down
                && resp.hovered()
                && ui.input(|i| i.pointer.primary_pressed())
                && let Some(press_pos) = ui
                    .input(|i| {
                        i.pointer
                            .press_origin()
                            .or_else(|| i.pointer.interact_pos())
                    })
                    .filter(|p| canvas_area.contains(*p))
            {
                let opts = paint_opts
                    .active_brush(state.active_tool)
                    .copied()
                    .unwrap_or_default();
                let params = BrushStrokeParams {
                    kind: if state.active_tool == EditorTool::Eraser {
                        BrushKind::Eraser
                    } else {
                        BrushKind::Brush
                    },
                    size_px: opts.size_px,
                    hardness: opts.hardness,
                    opacity: opts.opacity,
                    flow: opts.flow,
                    spacing: opts.spacing,
                    rgba: state.fg_color,
                };
                let cur_img = tf.screen_to_image_px(press_pos);
                let cur_px = [cur_img.x, cur_img.y];
                let shift_prev = if shift_down
                    && let Some((ld, ll, lt, prev_px)) = brush_canvas.last_stroke_end_px
                    && ld == doc.id
                    && ll == doc.active_layer_id
                    && lt == state.active_tool
                {
                    Some(prev_px)
                } else {
                    None
                };
                let begin_res = if let Some(prev_px) = shift_prev {
                    begin_live_brush_stroke(
                        doc_store,
                        doc.id,
                        params,
                        prev_px,
                        state.quick_mask_mode,
                    )
                    .map(|b1| {
                        let b2 = append_live_brush_points(doc_store, doc.id, &[cur_px]);
                        match (b1, b2) {
                            (Some(a), Some(b)) => Some([
                                a[0].min(b[0]),
                                a[1].min(b[1]),
                                a[2].max(b[2]),
                                a[3].max(b[3]),
                            ]),
                            (Some(a), None) | (None, Some(a)) => Some(a),
                            (None, None) => None,
                        }
                    })
                } else {
                    begin_live_brush_stroke(
                        doc_store,
                        doc.id,
                        params,
                        cur_px,
                        state.quick_mask_mode,
                    )
                };
                match begin_res {
                    Ok(dirty) => {
                        brush_canvas.stroke_active = true;
                        brush_canvas.stroke_doc_id = Some(doc.id);
                        brush_canvas.last_stroke_end_px =
                            Some((doc.id, doc.active_layer_id, state.active_tool, cur_px));
                        if let Some(bbox) = dirty {
                            pipeline.mark_canvas_rect_stale(bbox, doc.width, doc.height);
                            pipeline.invalidate_live_mask_overlays(
                                state.quick_mask_mode,
                                has_mask_view,
                            );
                        }
                    }
                    Err((_, msg)) => {
                        intents.push(EditorUiIntent::Notice(msg));
                    }
                }
            }
        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(bbox) = cancel_live_brush_stroke(doc_store, doc.id) {
                pipeline.mark_canvas_rect_stale(bbox, doc.width, doc.height);
                pipeline.invalidate_live_mask_overlays(state.quick_mask_mode, has_mask_view);
            }
            brush_canvas.stroke_active = false;
            brush_canvas.stroke_doc_id = None;
        } else if ui.input(|i| i.pointer.primary_down() && i.focused) {
            let mut pts: Vec<[f32; 2]> = Vec::new();
            ui.input(|i| {
                for ev in &i.events {
                    if let egui::Event::PointerMoved(p) = *ev {
                        let ip = tf.screen_to_image_px(p);
                        let pt = [ip.x, ip.y];
                        if pts.last().is_none_or(|&last| {
                            (last[0] - pt[0]).abs() > 1e-4 || (last[1] - pt[1]).abs() > 1e-4
                        }) {
                            pts.push(pt);
                        }
                    }
                }
                if let Some(cur) = i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()) {
                    let ip = tf.screen_to_image_px(cur);
                    let pt = [ip.x, ip.y];
                    if pts.last().is_none_or(|&last| {
                        (last[0] - pt[0]).abs() > 1e-4 || (last[1] - pt[1]).abs() > 1e-4
                    }) {
                        pts.push(pt);
                    }
                }
            });
            if !pts.is_empty() {
                if let Some(bbox) = append_live_brush_points(doc_store, doc.id, &pts) {
                    pipeline.mark_canvas_rect_stale(bbox, doc.width, doc.height);
                    pipeline.invalidate_live_mask_overlays(state.quick_mask_mode, has_mask_view);
                }
                if let Some(&last_pt) = pts.last() {
                    brush_canvas.last_stroke_end_px =
                        Some((doc.id, doc.active_layer_id, state.active_tool, last_pt));
                }
            }
        } else {
            commit_live_brush_stroke(doc_store, doc.id);
            brush_canvas.stroke_active = false;
            brush_canvas.stroke_doc_id = None;
            intents.push(EditorUiIntent::LiveStrokeCommitted);
        }
    } else if brush_canvas.stroke_active {
        commit_live_brush_stroke(doc_store, doc.id);
        brush_canvas.stroke_active = false;
        brush_canvas.stroke_doc_id = None;
        intents.push(EditorUiIntent::LiveStrokeCommitted);
    }

    // Eyedropper (I) tool & Temporary Alt+Left-Click/Drag Eyedropper on Brush/Eraser
    let eyedropper_mode = (state.active_tool == EditorTool::Eyedropper
        || (is_paint_tool && alt_down))
        && !space_pan_active
        && !brush_canvas.stroke_active
        && !has_modal
        && guide_drag.is_none()
        && brush_canvas.hud_resize_drag.is_none();
    if eyedropper_mode {
        if resp.hovered()
            && ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| canvas_area.contains(p))
        {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let sample_at =
            |pos: Pos2, brush_canvas: &mut BrushCanvasState, intents: &mut Vec<EditorUiIntent>| {
                let ip = tf.screen_to_image_px(pos);
                if let Some(rgba) = sample_document_color(
                    doc_store,
                    doc.id,
                    ip.x.floor() as i32,
                    ip.y.floor() as i32,
                    paint_opts.eyedropper_sample_all,
                ) {
                    brush_canvas.eyedropper_sampled = Some([rgba[0], rgba[1], rgba[2]]);
                    if rgba != state.fg_color {
                        intents.push(EditorUiIntent::Command(EditorCommand::SetForegroundColor {
                            rgba,
                        }));
                    }
                }
            };
        if resp.hovered()
            && ui.input(|i| i.pointer.primary_pressed())
            && let Some(pos) = ui
                .input(|i| {
                    i.pointer
                        .press_origin()
                        .or_else(|| i.pointer.interact_pos())
                })
                .filter(|p| canvas_area.contains(*p))
        {
            brush_canvas.eyedropper_drag =
                Some([state.fg_color[0], state.fg_color[1], state.fg_color[2]]);
            sample_at(pos, brush_canvas, &mut intents);
        } else if brush_canvas.eyedropper_drag.is_some()
            && ui.input(|i| i.pointer.primary_down())
            && let Some(pos) =
                ui.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()))
        {
            sample_at(pos, brush_canvas, &mut intents);
        }
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        brush_canvas.eyedropper_drag = None;
        brush_canvas.eyedropper_sampled = None;
    }

    // Crop Tool (C): Init scrim, single-click full canvas, draw new, move, 8-handle resize
    if transform_session.is_none() && state.active_tool == EditorTool::Crop {
        handle_crop_input(
            ui,
            resp,
            canvas_area,
            state,
            doc,
            tf,
            pt_per_px,
            space_down,
            shift_down,
            has_modal,
            guide_drag.is_some(),
            crop_tool,
        );
    } else {
        crop_tool.drag = None;
    }

    // Vector / Shape / Pen / PathSelect / Free Transform (`Ctrl+T`) input
    let _consumed_vt = handle_vector_and_transform_input(
        ui,
        resp,
        canvas_area,
        state,
        doc,
        doc_store,
        &tf,
        space_down,
        ctrl_down,
        shift_down,
        alt_down,
        has_modal,
        guide_drag.is_some(),
        shape_opts,
        pen_draft,
        transform_session,
        vector_canvas,
        next_gesture_seq,
        &mut intents,
    );

    // Paint Bucket / Flood Fill Tool (`G`)
    if !has_modal
        && !space_down
        && guide_drag.is_none()
        && transform_session.is_none()
        && state.active_tool == EditorTool::PaintBucket
    {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if resp.clicked_by(PointerButton::Primary)
            && let Some(pos) = resp.interact_pointer_pos()
            && canvas_area.contains(pos)
        {
            let img_pt = tf.screen_to_image_px(pos);
            intents.push(EditorUiIntent::Command(EditorCommand::FloodFill {
                x: img_pt.x.floor() as i32,
                y: img_pt.y.floor() as i32,
                rgba: state.fg_color,
                opacity: fill_opts.opacity,
                tolerance: fill_opts.tolerance,
                contiguous: fill_opts.contiguous,
                sample_all_layers: fill_opts.sample_all_layers,
                blend_mode: fill_opts.blend_mode,
            }));
        }
    }

    // Interactive Gradient Tool (`G`): drag start -> end, reposition handles, Enter commit / Esc cancel
    if !has_modal
        && !space_down
        && guide_drag.is_none()
        && transform_session.is_none()
        && state.active_tool == EditorTool::Gradient
    {
        let _ = gradient_opts;
        if let Some(d) = gradient_draft.as_ref()
            && d.doc_id != doc.id
        {
            *gradient_draft = None;
        }
        if gradient_draft.is_some() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                intents.push(EditorUiIntent::CommitGradientRequested);
            } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                intents.push(EditorUiIntent::CancelGradientRequested);
            }
        }
        let hover_pos = ui.input(|i| {
            i.pointer
                .interact_pos()
                .or_else(|| i.pointer.hover_pos())
                .or_else(|| i.pointer.latest_pos())
        });
        let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let primary_released = ui.input(|i| i.pointer.primary_released());

        if let Some(pos) = hover_pos
            && canvas_area.contains(pos)
        {
            let mut cursor = CursorIcon::Crosshair;
            if let Some(draft) = gradient_draft.as_ref() {
                let s0 =
                    tf.image_to_screen_pos(Vec2::new(draft.start[0] as f32, draft.start[1] as f32));
                let s1 =
                    tf.image_to_screen_pos(Vec2::new(draft.end[0] as f32, draft.end[1] as f32));
                if pos.distance(s0) <= 10.0 || pos.distance(s1) <= 10.0 {
                    cursor = CursorIcon::Grab;
                }
            }
            ui.ctx().set_cursor_icon(cursor);

            if primary_pressed && resp.hovered() {
                let img = tf.screen_to_image_px(pos);
                let doc_p = [f64::from(img.x), f64::from(img.y)];
                let hit = gradient_draft.as_ref().and_then(|draft| {
                    let s0 = tf.image_to_screen_pos(Vec2::new(
                        draft.start[0] as f32,
                        draft.start[1] as f32,
                    ));
                    let s1 =
                        tf.image_to_screen_pos(Vec2::new(draft.end[0] as f32, draft.end[1] as f32));
                    if pos.distance(s0) <= 10.0 {
                        Some(GradientDragHandle::Start)
                    } else if pos.distance(s1) <= 10.0 {
                        Some(GradientDragHandle::End)
                    } else {
                        // Distance to line segment
                        let seg = s1 - s0;
                        let len_sq = seg.length_sq().max(1.0);
                        let t = ((pos - s0).dot(seg) / len_sq).clamp(0.0, 1.0);
                        let proj = s0 + seg * t;
                        (pos.distance(proj) <= 7.0).then_some(GradientDragHandle::Line)
                    }
                });
                if let (Some(h), Some(draft)) = (hit, gradient_draft.as_mut()) {
                    draft.drag_handle = Some(h);
                    draft.drag_start_px = doc_p;
                    draft.orig_start = draft.start;
                    draft.orig_end = draft.end;
                } else {
                    *gradient_draft = Some(GradientDraftState {
                        doc_id: doc.id,
                        start: doc_p,
                        end: doc_p,
                        drag_handle: Some(GradientDragHandle::Creating),
                        drag_start_px: doc_p,
                        orig_start: doc_p,
                        orig_end: doc_p,
                    });
                }
            }
        }
        if primary_down
            && let Some(draft) = gradient_draft.as_mut()
            && let Some(handle) = draft.drag_handle
            && let Some(pos) = hover_pos
        {
            let img = tf.screen_to_image_px(pos);
            let mut cur = [f64::from(img.x), f64::from(img.y)];
            let snap_from = |anchor: [f64; 2], pt: [f64; 2]| -> [f64; 2] {
                if !shift_down {
                    return pt;
                }
                let dx = pt[0] - anchor[0];
                let dy = pt[1] - anchor[1];
                let len = dx.hypot(dy);
                let step = std::f64::consts::PI / 12.0; // 15°
                let ang = (dy.atan2(dx) / step).round() * step;
                [anchor[0] + len * ang.cos(), anchor[1] + len * ang.sin()]
            };
            match handle {
                GradientDragHandle::Creating | GradientDragHandle::End => {
                    cur = snap_from(draft.start, cur);
                    draft.end = cur;
                }
                GradientDragHandle::Start => {
                    cur = snap_from(draft.end, cur);
                    draft.start = cur;
                }
                GradientDragHandle::Line => {
                    let dx = cur[0] - draft.drag_start_px[0];
                    let dy = cur[1] - draft.drag_start_px[1];
                    draft.start = [draft.orig_start[0] + dx, draft.orig_start[1] + dy];
                    draft.end = [draft.orig_end[0] + dx, draft.orig_end[1] + dy];
                }
            }
        }
        if primary_released && let Some(draft) = gradient_draft.as_mut() {
            draft.drag_handle = None;
            if (draft.end[0] - draft.start[0]).hypot(draft.end[1] - draft.start[1]) < 2.0 {
                *gradient_draft = None;
            }
        }
    }

    // Liquify Tool (`Shift+X`): live warp strokes coalesced into 1 Undo step via gesture_id
    if !has_modal
        && !space_down
        && guide_drag.is_none()
        && transform_session.is_none()
        && state.active_tool == EditorTool::Liquify
    {
        let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let primary_released = ui.input(|i| i.pointer.primary_released());
        let pointer = ui.input(|i| {
            i.pointer
                .interact_pos()
                .or_else(|| i.pointer.hover_pos())
                .or_else(|| i.pointer.latest_pos())
        });
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if primary_pressed
            && resp.hovered()
            && let Some(pos) = pointer
            && canvas_area.contains(pos)
        {
            let img = tf.screen_to_image_px(pos);
            let pt = [f64::from(img.x), f64::from(img.y)];
            *next_gesture_seq += 1;
            let gid = format!("liquify-{}", *next_gesture_seq);
            *liquify_drag = Some(LiquifyDragState {
                last_px: pt,
                gesture_id: gid.clone(),
            });
            if liquify_opts.mode != editor_protocol::LiquifyMode::Push {
                intents.push(EditorUiIntent::Command(EditorCommand::LiquifyStroke {
                    points: vec![pt],
                    params: liquify_opts.to_params(),
                    gesture_id: Some(gid),
                }));
            }
        }
        if primary_down
            && let Some(drag) = liquify_drag.as_mut()
            && let Some(pos) = pointer
        {
            let img = tf.screen_to_image_px(pos);
            let cur = [f64::from(img.x), f64::from(img.y)];
            let dist = (cur[0] - drag.last_px[0]).hypot(cur[1] - drag.last_px[1]);
            if dist >= 1.5 {
                let prev = drag.last_px;
                drag.last_px = cur;
                intents.push(EditorUiIntent::Command(EditorCommand::LiquifyStroke {
                    points: vec![prev, cur],
                    params: liquify_opts.to_params(),
                    gesture_id: Some(drag.gesture_id.clone()),
                }));
            }
        }
        if primary_released || !primary_down {
            *liquify_drag = None;
        }
    } else {
        *liquify_drag = None;
    }

    // Text Tool click-to-place on canvas
    if !has_modal
        && !space_down
        && transform_session.is_none()
        && state.active_tool == EditorTool::Text
        && resp.clicked_by(PointerButton::Primary)
        && let Some(pos) = resp.interact_pointer_pos()
        && canvas_area.contains(pos)
    {
        let scale = tf.effective_scale.max(1e-5);
        let cx = (pos.x - tf.image_rect.left()) / scale;
        let cy = (pos.y - tf.image_rect.top()) / scale;
        intents.push(EditorUiIntent::AddTextLayer {
            name: None,
            spec: editor_protocol::TextLayerSpec {
                text: if text_opts.text.trim().is_empty() {
                    "Text".to_owned()
                } else {
                    text_opts.text.clone()
                },
                x: cx,
                y: cy,
                font_size: text_opts.font_size,
                color: state.fg_color,
                align: text_opts.align,
                bold: text_opts.bold,
                italic: text_opts.italic,
                line_height: text_opts.line_height,
                letter_spacing: text_opts.letter_spacing,
                max_width: None,
            },
        });
    }

    (intents, hovered_guide_id, suppress_context_menu)
}

#[allow(clippy::too_many_arguments)]
fn sync_and_paint_tiled_canvas(
    ctx: &egui::Context,
    stage_painter: &egui::Painter,
    canvas_area: Rect,
    doc_summary: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    pipeline: &mut CanvasPipelineState,
    tf: ViewportTransform,
    pan: Vec2,
    zoom: f32,
    is_interacting: bool,
) {
    let doc_id = doc_summary.id;
    let level_dims = build_level_dims(doc_summary.width, doc_summary.height);

    // Fast read-lock probe first so idle / pan / zoom / metadata-only frames never take a write lock.
    let (structural_gen, doc_revision, drained_dirty) = {
        let probe = {
            let guard = match doc_store.read() {
                Ok(g) => g,
                Err(_) => return,
            };
            let Some(doc) = guard.get(doc_id) else {
                return;
            };
            (
                doc.structural_generation,
                doc.doc_revision,
                !doc.dirty_tiles.is_empty(),
            )
        };
        if probe.2 {
            let mut guard = match doc_store.write() {
                Ok(g) => g,
                Err(_) => return,
            };
            let Some(doc) = guard.get_mut(doc_id) else {
                return;
            };
            let dirty = doc.dirty_tiles.drain_all();
            (doc.structural_generation, doc.doc_revision, dirty)
        } else {
            (probe.0, probe.1, Vec::new())
        }
    };

    // Unique structural key combining doc_id + structural_generation so different docs never collide
    let pool_gen = (doc_id.0 << 32) ^ structural_gen;
    let doc_or_struct_changed =
        pipeline.last_doc_id != Some(doc_id) || pipeline.last_structural_gen != pool_gen;
    let was_stable_idle = !doc_or_struct_changed
        && drained_dirty.is_empty()
        && pipeline.last_doc_revision == doc_revision
        && !pipeline.in_flight_overview
        && pipeline.in_flight_tiles.is_empty()
        && (pipeline.last_pan[0] - pan.x).abs() < 1e-3
        && (pipeline.last_pan[1] - pan.y).abs() < 1e-3
        && (pipeline.last_zoom - zoom).abs() < 1e-5;

    if doc_or_struct_changed {
        if pipeline.last_doc_id != Some(doc_id) {
            pipeline.src_preview_cache = None;
            pipeline.resize_preview_key = None;
            pipeline.resize_preview_tex = None;
        }
        pipeline.gpu_pool.ensure_generation(pool_gen);
        pipeline.in_flight_tiles.clear();
        pipeline.in_flight_overview = false;
        pipeline.deferred_overview_dirty_rect = None;
        pipeline.last_doc_id = Some(doc_id);
        pipeline.last_structural_gen = pool_gen;
        pipeline.last_doc_revision = doc_revision;
        pipeline.last_pixel_revision = doc_revision;
        pipeline.last_uploaded_revision = 0;
        pipeline
            .worker
            .set_active_document(Some(doc_id), structural_gen, doc_revision);
        pipeline.worker.enqueue_overview(OverviewJob {
            doc_id,
            structural_gen,
            doc_revision,
            kind: OverviewJobKind::Full,
        });
        pipeline.in_flight_overview = true;
    } else if !drained_dirty.is_empty() {
        pipeline.last_doc_revision = doc_revision;
        pipeline.last_pixel_revision = doc_revision;
        pipeline.last_uploaded_revision = 0;
        if let Some(dirty_rect) =
            dirty_tiles_canvas_rect(&drained_dirty, doc_summary.width, doc_summary.height)
        {
            pipeline
                .gpu_pool
                .mark_canvas_rect_stale(pool_gen, dirty_rect, &level_dims);
            pipeline
                .in_flight_tiles
                .retain(|(d, g, _, _, _)| !(*d == doc_id && *g == structural_gen));
            pipeline.worker.invalidate_dirty_tiles(
                doc_id,
                structural_gen,
                doc_revision,
                drained_dirty,
            );
            let ppp_now = ctx.pixels_per_point().clamp(0.5, 4.0);
            let active_lod_now =
                TiledViewportPool::choose_lod(tf.effective_scale * ppp_now, level_dims.len());
            let overview_lod = level_dims.len().saturating_sub(1) as u8;
            let has_ov = pipeline.gpu_pool.has_overview_generation(pool_gen);
            if is_interacting && has_ov && active_lod_now < overview_lod {
                // Phase P2 interactive mode: defer off-LOD overview refresh until gesture commit
                pipeline.deferred_overview_dirty_rect = match pipeline.deferred_overview_dirty_rect
                {
                    Some(prev) => Some([
                        prev[0].min(dirty_rect[0]),
                        prev[1].min(dirty_rect[1]),
                        prev[2].max(dirty_rect[2]),
                        prev[3].max(dirty_rect[3]),
                    ]),
                    None => Some(dirty_rect),
                };
            } else {
                let merged_rect = match pipeline.deferred_overview_dirty_rect.take() {
                    Some(prev) => [
                        prev[0].min(dirty_rect[0]),
                        prev[1].min(dirty_rect[1]),
                        prev[2].max(dirty_rect[2]),
                        prev[3].max(dirty_rect[3]),
                    ],
                    None => dirty_rect,
                };
                let ov_kind = if has_ov {
                    OverviewJobKind::Subrect(merged_rect)
                } else {
                    OverviewJobKind::Full
                };
                pipeline.worker.enqueue_overview(OverviewJob {
                    doc_id,
                    structural_gen,
                    doc_revision,
                    kind: ov_kind,
                });
                pipeline.in_flight_overview = true;
            }
        }
    } else if pipeline.last_doc_revision != doc_revision {
        // Metadata-only edit (e.g. RenameLayer, SetLayerLocked): 0 dirty tiles -> 0 recomposite, 0 upload!
        pipeline.last_doc_revision = doc_revision;
    }

    // Idle/commit phase: flush any deferred overview subrect accumulated during interactive drag
    if !is_interacting && let Some(deferred_rect) = pipeline.deferred_overview_dirty_rect.take() {
        let ov_kind = if pipeline.gpu_pool.has_overview_generation(pool_gen) {
            OverviewJobKind::Subrect(deferred_rect)
        } else {
            OverviewJobKind::Full
        };
        pipeline.worker.enqueue_overview(OverviewJob {
            doc_id,
            structural_gen,
            doc_revision,
            kind: ov_kind,
        });
        pipeline.in_flight_overview = true;
    }

    // Drain completed GPU uploads with time-budgeted cap (<= 3 ms or <= 12 tiles/frame)
    let ppp = ctx.pixels_per_point().clamp(0.5, 4.0);
    let effective_pixel_scale = tf.effective_scale * ppp;
    let tile_opts = tile_texture_options_for_scale(effective_pixel_scale);
    let tile_bytes = (VIEWPORT_TILE_SIZE_PX as u64) * (VIEWPORT_TILE_SIZE_PX as u64) * 4;

    let upload_t0 = Instant::now();
    let mut tile_uploads_this_frame = 0usize;
    let mut total_uploads_this_frame = 0u64;
    let mut hit_upload_cap = false;
    while let Some(done) = pipeline.worker.try_recv() {
        match done {
            CompletedCanvasWork::OverviewFull {
                doc_id: d,
                structural_gen: g,
                doc_revision: rev,
                size,
                rgba8,
            } => {
                if d == doc_id && g == structural_gen && rev >= pipeline.last_uploaded_revision {
                    pipeline.in_flight_overview = false;
                    let bytes = (size[0] as u64) * (size[1] as u64) * 4;
                    pipeline
                        .gpu_pool
                        .upload_overview(ctx, pool_gen, size, &rgba8);
                    pipeline.gpu_uploads_total += 1;
                    pipeline.gpu_uploaded_bytes_total += bytes;
                    total_uploads_this_frame += 1;
                    if rev < pipeline.last_pixel_revision {
                        pipeline.worker.enqueue_overview(OverviewJob {
                            doc_id,
                            structural_gen,
                            doc_revision,
                            kind: OverviewJobKind::Full,
                        });
                        pipeline.in_flight_overview = true;
                    }
                }
            }
            CompletedCanvasWork::OverviewPartial {
                doc_id: d,
                structural_gen: g,
                doc_revision: rev,
                subrect,
            } => {
                if d == doc_id && g == structural_gen && rev >= pipeline.last_uploaded_revision {
                    pipeline.in_flight_overview = false;
                    let bytes = (subrect.size[0] as u64) * (subrect.size[1] as u64) * 4;
                    if pipeline.gpu_pool.update_overview_partial(
                        pool_gen,
                        subrect.pos,
                        subrect.size,
                        &subrect.rgba8,
                    ) {
                        pipeline.gpu_uploads_total += 1;
                        pipeline.gpu_uploaded_bytes_total += bytes;
                        total_uploads_this_frame += 1;
                    } else {
                        // Overview not resident yet -> request full overview
                        pipeline.worker.enqueue_overview(OverviewJob {
                            doc_id,
                            structural_gen,
                            doc_revision,
                            kind: OverviewJobKind::Full,
                        });
                        pipeline.in_flight_overview = true;
                    }
                }
            }
            CompletedCanvasWork::TileBatch {
                doc_id: d,
                structural_gen: g,
                doc_revision: rev,
                tiles,
            } => {
                for (key, _) in &tiles {
                    pipeline.in_flight_tiles.remove(&(
                        d,
                        key.generation,
                        key.level,
                        key.tile_x,
                        key.tile_y,
                    ));
                }
                // Atomic visible-batch swap: upload EVERY tile in this revision together in the
                // same frame so no partial/torn regions can ever appear on screen.
                if d == doc_id && g == structural_gen && rev >= pipeline.last_uploaded_revision {
                    let keep_stale = rev < pipeline.last_pixel_revision;
                    pipeline.last_uploaded_revision = rev;
                    for (mut key, upload) in tiles {
                        key.generation = pool_gen;
                        pipeline.gpu_pool.upload_tile_with_options_and_stale(
                            ctx, key, upload, tile_opts, keep_stale,
                        );
                        pipeline.gpu_uploads_total += 1;
                        pipeline.gpu_uploaded_bytes_total += tile_bytes;
                        total_uploads_this_frame += 1;
                        tile_uploads_this_frame += 1;
                    }
                }
            }
            CompletedCanvasWork::Tile {
                doc_id: d,
                doc_revision: rev,
                mut key,
                upload,
            } => {
                pipeline.in_flight_tiles.remove(&(
                    d,
                    key.generation,
                    key.level,
                    key.tile_x,
                    key.tile_y,
                ));
                if d == doc_id
                    && key.generation == structural_gen
                    && rev >= pipeline.last_pixel_revision
                {
                    key.generation = pool_gen;
                    pipeline
                        .gpu_pool
                        .upload_tile_with_options(ctx, key, upload, tile_opts);
                    pipeline.gpu_uploads_total += 1;
                    pipeline.gpu_uploaded_bytes_total += tile_bytes;
                    total_uploads_this_frame += 1;
                    tile_uploads_this_frame += 1;
                    if tile_uploads_this_frame >= MAX_TILE_UPLOADS_PER_FRAME_BURST
                        || upload_t0.elapsed().as_secs_f64() * 1000.0 >= MAX_TILE_UPLOAD_BUDGET_MS
                    {
                        hit_upload_cap = true;
                        break;
                    }
                }
            }
        }
    }

    // Paint composited canvas with zero alpha double-compositing
    let report = pipeline
        .gpu_pool
        .paint_mutable_tiled_canvas(MutableTiledPaintCtx {
            painter: stage_painter,
            canvas_rect: canvas_area,
            image_rect: tf.image_rect,
            structural_generation: pool_gen,
            level_dims: &level_dims,
            effective_pixel_scale,
        });

    pipeline.gpu_cache_hits_total += report.gpu_cache_hits;
    pipeline.gpu_cache_misses_total += report.gpu_cache_misses;

    // Schedule missing + stale + filter-mismatch visible tiles first, then 1-tile prefetch ring
    let mut to_enqueue = Vec::new();
    for &(tx, ty) in report
        .missing_visible_tiles
        .iter()
        .chain(report.stale_visible_tiles.iter())
        .chain(report.filter_mismatch_tiles.iter())
    {
        let flight_key = (doc_id, structural_gen, report.active_lod, tx, ty);
        if pipeline.in_flight_tiles.insert(flight_key) {
            to_enqueue.push(TileJob {
                doc_id,
                structural_gen,
                doc_revision,
                lod: report.active_lod,
                tile_x: tx,
                tile_y: ty,
                is_visible: true,
            });
        }
    }
    if !is_interacting
        && report.missing_visible_tiles.is_empty()
        && report.stale_visible_tiles.is_empty()
        && !hit_upload_cap
    {
        for &(tx, ty) in &report.missing_prefetch_tiles {
            let flight_key = (doc_id, structural_gen, report.active_lod, tx, ty);
            if pipeline.in_flight_tiles.insert(flight_key) {
                to_enqueue.push(TileJob {
                    doc_id,
                    structural_gen,
                    doc_revision,
                    lod: report.active_lod,
                    tile_x: tx,
                    tile_y: ty,
                    is_visible: false,
                });
            }
        }
    }
    if !to_enqueue.is_empty() {
        pipeline.worker.enqueue_tiles(&to_enqueue);
    }

    pipeline.gpu_uploads_last_frame = total_uploads_this_frame;
    if was_stable_idle && total_uploads_this_frame > 0 {
        pipeline.idle_gpu_uploads_total += total_uploads_this_frame;
    }
    pipeline.last_pan = [pan.x, pan.y];
    pipeline.last_zoom = zoom;

    // Only request repaint if we hit the per-frame upload cap and still have completed tiles waiting.
    // Otherwise the worker thread calls `ctx.request_repaint()` when new tiles finish -> 0 idle repaints!
    if hit_upload_cap {
        ctx.request_repaint();
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_canvas_overlays(
    ctx: &egui::Context,
    painter: &egui::Painter,
    stage_painter: &egui::Painter,
    avail: Rect,
    canvas_area: Rect,
    state: &EditorState,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    tf: ViewportTransform,
    ppp: f32,
    border_strong: Color32,
    accent: Color32,
    ruler_bg: Color32,
    ruler_border: Color32,
    ruler_text: Color32,
    hover_pos: Option<Pos2>,
    hovered_guide_id: Option<u64>,
    guide_drag: Option<&GuideDragState>,
    selection_drag: Option<&SelectionDragState>,
    crop_tool: &CropToolState,
    transform_session: Option<&TransformSession>,
    active_snaps: &[ActiveSnapLine],
) {
    let doc_rect = tf.image_rect;
    let zoom = tf.effective_scale;

    // Subtle document frame border
    stage_painter.rect_stroke(
        doc_rect,
        0.0,
        Stroke::new(1.0, border_strong),
        egui::StrokeKind::Outside,
    );

    // Active layer bounding outline when Move tool is selected
    if state.active_tool == EditorTool::Move
        && let Some(aid) = doc.active_layer_id
        && let Some(layer) = doc.layers.iter().find(|l| l.id == aid)
        && let Some([bx0, by0, bx1, by1]) = layer.bounds_px
    {
        let p0 = tf.image_to_screen_pos(Vec2::new(bx0 as f32, by0 as f32));
        let p1 = tf.image_to_screen_pos(Vec2::new(bx1 as f32, by1 as f32));
        stage_painter.rect_stroke(
            Rect::from_min_max(p0, p1),
            0.0,
            Stroke::new(1.0, accent),
            egui::StrokeKind::Middle,
        );
    }

    // Crisp 1px screen-space Marching Ants for active selection + live selection drag preview
    // (Hidden while Quick Mask Mode or Crop Tool is active, without touching doc.selection)
    let vector_target_active = matches!(
        state.active_tool,
        EditorTool::ObjectSelect | EditorTool::PathSelect | EditorTool::Pen | EditorTool::Shape
    ) && doc
        .active_layer_id
        .and_then(|id| doc.layers.iter().find(|l| l.id == id))
        .is_some_and(|layer| layer.kind == editor_protocol::LayerKind::Vector);
    let transforming_selection = transform_session.is_some_and(|s| s.doc_id == doc.id);
    if !state.quick_mask_mode
        && state.show_selection_edges
        && state.active_tool != EditorTool::Crop
        && (!vector_target_active || transforming_selection)
        && (doc.selection.is_some() || selection_drag.is_some())
    {
        paint_selection_marching_ants(
            ctx,
            stage_painter,
            canvas_area,
            doc,
            doc_store,
            tf,
            ppp,
            selection_drag,
            transform_session,
        );
    }

    // Subtle empty-canvas info badge when 0 layer tiles are allocated
    let total_tiles: usize = doc.layers.iter().map(|l| l.pixel_tile_count).sum();
    if total_tiles == 0 && doc_rect.width() > 140.0 && doc_rect.height() > 60.0 {
        stage_painter.text(
            doc_rect.center(),
            Align2::CENTER_CENTER,
            format!(
                "{} × {} px · {} sparse layer{}",
                doc.width,
                doc.height,
                doc.layers.len(),
                if doc.layers.len() == 1 { "" } else { "s" }
            ),
            FontId::proportional(DesignTokens::TEXT_CAPTION),
            Color32::from_rgba_unmultiplied(128, 128, 136, 180),
        );
    }

    // Configurable Document Grid overlay (major + subdivisions + Lines / Dashed / Dots)
    if state.show_grid {
        paint_grid_overlay(stage_painter, canvas_area, doc, tf, state);
    }

    // Guides overlay (with hover highlight and live drag preview)
    if state.show_guides {
        let base_guide_col = Color32::from_rgb(56, 189, 248);
        let hover_guide_col = Color32::from_rgb(125, 224, 255);
        for g in &doc.guides {
            if guide_drag.and_then(|d| d.guide_id) == Some(g.id) {
                continue;
            }
            let is_hovered = hovered_guide_id == Some(g.id);
            let stroke = Stroke::new(
                if is_hovered { 1.5 } else { 1.0 },
                if is_hovered {
                    hover_guide_col
                } else {
                    base_guide_col
                },
            );
            match g.orientation {
                GuideOrientation::Vertical => {
                    let sx = tf.image_to_screen_pos(Vec2::new(g.position_px, 0.0)).x;
                    if sx >= canvas_area.left() && sx <= canvas_area.right() {
                        stage_painter.line_segment(
                            [
                                Pos2::new(sx, canvas_area.top()),
                                Pos2::new(sx, canvas_area.bottom()),
                            ],
                            stroke,
                        );
                    }
                }
                GuideOrientation::Horizontal => {
                    let sy = tf.image_to_screen_pos(Vec2::new(0.0, g.position_px)).y;
                    if sy >= canvas_area.top() && sy <= canvas_area.bottom() {
                        stage_painter.line_segment(
                            [
                                Pos2::new(canvas_area.left(), sy),
                                Pos2::new(canvas_area.right(), sy),
                            ],
                            stroke,
                        );
                    }
                }
            }
        }
    }

    // Live preview for guide currently being created from ruler or repositioned
    if let Some(gd) = guide_drag {
        let preview_col = if gd.inside_canvas {
            Color32::from_rgb(125, 224, 255)
        } else {
            Color32::from_rgb(248, 113, 113)
        };
        let stroke = Stroke::new(1.5, preview_col);
        match gd.orientation {
            GuideOrientation::Vertical => {
                let sx = tf.image_to_screen_pos(Vec2::new(gd.position_px, 0.0)).x;
                stage_painter.line_segment(
                    [
                        Pos2::new(sx, canvas_area.top()),
                        Pos2::new(sx, canvas_area.bottom()),
                    ],
                    stroke,
                );
            }
            GuideOrientation::Horizontal => {
                let sy = tf.image_to_screen_pos(Vec2::new(0.0, gd.position_px)).y;
                stage_painter.line_segment(
                    [
                        Pos2::new(canvas_area.left(), sy),
                        Pos2::new(canvas_area.right(), sy),
                    ],
                    stroke,
                );
            }
        }
        if let Some(hpos) = hover_pos {
            let label = if !gd.inside_canvas {
                if gd.guide_id.is_some() {
                    "Release to delete".to_owned()
                } else {
                    "Drag onto canvas".to_owned()
                }
            } else {
                match gd.orientation {
                    GuideOrientation::Horizontal => format!("Y: {:.0} px", gd.position_px),
                    GuideOrientation::Vertical => format!("X: {:.0} px", gd.position_px),
                }
            };
            let badge_pos = Pos2::new(
                (hpos.x + 12.0).min(canvas_area.right() - 96.0),
                (hpos.y - 20.0).max(canvas_area.top() + 4.0),
            );
            let galley = stage_painter.layout_no_wrap(
                label,
                FontId::proportional(DesignTokens::TEXT_CAPTION),
                Color32::WHITE,
            );
            let bg_rect = Rect::from_min_size(badge_pos, galley.size() + Vec2::new(10.0, 4.0));
            stage_painter.rect_filled(
                bg_rect,
                3.0,
                Color32::from_rgba_unmultiplied(20, 22, 28, 220),
            );
            stage_painter.rect_stroke(
                bg_rect,
                3.0,
                Stroke::new(1.0, preview_col),
                egui::StrokeKind::Inside,
            );
            stage_painter.galley(badge_pos + Vec2::new(5.0, 2.0), galley, Color32::WHITE);
        }
    }

    // Smart Guide alignment lines during MoveLayer or Guide drag
    let guide_snap_slice: [ActiveSnapLine; 1];
    let snap_lines: &[ActiveSnapLine] = if !active_snaps.is_empty() {
        active_snaps
    } else if let Some(s) = guide_drag.and_then(|d| d.active_snap) {
        guide_snap_slice = [s];
        &guide_snap_slice
    } else {
        &[]
    };
    for snap in snap_lines {
        let col = match snap.kind {
            SnapKind::Guide => Color32::from_rgb(56, 220, 255),
            SnapKind::Grid => Color32::from_rgba_unmultiplied(120, 180, 255, 200),
            SnapKind::CanvasEdge
            | SnapKind::CanvasCenter
            | SnapKind::LayerEdge
            | SnapKind::LayerCenter => Color32::from_rgb(255, 64, 168),
        };
        let stroke = Stroke::new(1.0, col);
        match snap.orientation {
            GuideOrientation::Vertical => {
                let sx = tf.image_to_screen_pos(Vec2::new(snap.position_px, 0.0)).x;
                if sx >= canvas_area.left() && sx <= canvas_area.right() {
                    stage_painter.line_segment(
                        [
                            Pos2::new(sx, canvas_area.top()),
                            Pos2::new(sx, canvas_area.bottom()),
                        ],
                        stroke,
                    );
                }
            }
            GuideOrientation::Horizontal => {
                let sy = tf.image_to_screen_pos(Vec2::new(0.0, snap.position_px)).y;
                if sy >= canvas_area.top() && sy <= canvas_area.bottom() {
                    stage_painter.line_segment(
                        [
                            Pos2::new(canvas_area.left(), sy),
                            Pos2::new(canvas_area.right(), sy),
                        ],
                        stroke,
                    );
                }
            }
        }
    }

    // Crop Tool overlay (Init full-image scrim or 4-sided scrim + crisp border + Rule of Thirds + 8 handles)
    if state.active_tool == EditorTool::Crop {
        paint_crop_overlay(stage_painter, tf, crop_tool, hover_pos, accent);
    }

    // Rulers overlay (top & left) with live cursor tick
    if state.show_rulers {
        paint_rulers(
            painter,
            avail,
            doc_rect,
            zoom,
            ruler_bg,
            ruler_border,
            ruler_text,
            accent,
            hover_pos,
        );
    }
}

fn paint_dashed_segment(
    painter: &egui::Painter,
    a: Pos2,
    b: Pos2,
    dash_pt: f32,
    gap_pt: f32,
    stroke: Stroke,
) {
    let delta = b - a;
    let len = delta.length();
    if len <= 0.5 {
        return;
    }
    let dir = delta / len;
    let period = (dash_pt + gap_pt).max(2.0);
    let mut t = 0.0;
    while t < len {
        let t1 = (t + dash_pt).min(len);
        painter.line_segment([a + dir * t, a + dir * t1], stroke);
        t += period;
    }
}

/// Paints the Photoshop-style translucent Rubylith red overlay for Quick Mask Mode (`Q`).
/// Caches the sampled RGBA texture by `(doc_id, selection_revision)` so stationary frames
/// perform zero CPU sampling and zero GPU uploads.
fn paint_quick_mask_overlay(
    ctx: &egui::Context,
    stage_painter: &egui::Painter,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    pipeline: &mut CanvasPipelineState,
    tf: ViewportTransform,
) {
    let live_rev = doc_store.read().ok().and_then(|store| {
        store
            .get(doc.id)
            .and_then(|d| d.selection().map(|s| s.revision()))
    });
    let Some(sel_rev) = live_rev else {
        // No selection -> all pixels are masked (translucent rubylith over entire canvas)
        stage_painter.rect_filled(
            tf.image_rect,
            0.0,
            Color32::from_rgba_unmultiplied(220, 32, 32, 130),
        );
        return;
    };
    let cache_key = (doc.id, sel_rev);
    if pipeline.quick_mask_cache_key != Some(cache_key) || pipeline.quick_mask_tex.is_none() {
        let sampled = doc_store.read().ok().and_then(|store| {
            let d = store.get(doc.id)?;
            let sel = d.selection()?;
            Some(sel.sample_quick_mask_rgba(d.canvas_width, d.canvas_height, 1024))
        });
        if let Some((tw, th, rgba)) = sampled
            && tw > 0
            && th > 0
        {
            let img = egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &rgba);
            let tex = ctx.load_texture(
                format!("quick_mask_{}_{}", doc.id.0, sel_rev),
                img,
                egui::TextureOptions::LINEAR,
            );
            pipeline.quick_mask_tex = Some(tex);
            pipeline.quick_mask_cache_key = Some(cache_key);
        }
    }
    if let Some(tex) = pipeline.quick_mask_tex.as_ref() {
        stage_painter.image(
            tex.id(),
            tf.image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_brush_and_eyedropper_overlays(
    ui: &Ui,
    resp: &egui::Response,
    stage_painter: &egui::Painter,
    canvas_area: Rect,
    state: &EditorState,
    tf: ViewportTransform,
    paint_opts: &PaintToolOptions,
    brush_canvas: &mut BrushCanvasState,
    has_modal: bool,
) {
    let (hover_pos, interact_pos, space_down, alt_down, now) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
            i.key_down(Key::Space),
            i.modifiers.alt,
            i.time,
        )
    });

    // 1. 2-Half Color Sampling Loupe Ring while dragging Eyedropper
    if let (Some(old_rgb), Some(new_rgb), Some(pos)) = (
        brush_canvas.eyedropper_drag,
        brush_canvas.eyedropper_sampled,
        interact_pos.or(hover_pos),
    ) {
        paint_eyedropper_loupe(stage_painter, pos, old_rgb, new_rgb);
        return;
    }

    let is_paint_tool = matches!(state.active_tool, EditorTool::Brush | EditorTool::Eraser);
    if !is_paint_tool {
        brush_canvas.hud_preview_until = None;
        return;
    }
    let Some(opts) = paint_opts.active_brush(state.active_tool) else {
        return;
    };

    // 2. Live Alt+Right-Drag Size / Hardness HUD
    if let Some((anchor, _, _)) = brush_canvas.hud_resize_drag {
        paint_brush_size_hardness_hud(stage_painter, anchor, opts, tf.effective_scale, canvas_area);
        return;
    }

    // 3. Brief 0.6s HUD preview after `[`/`]` / `Shift+[/]`
    if let Some(until) = brush_canvas.hud_preview_until {
        if now < until {
            let center = hover_pos
                .filter(|p| canvas_area.contains(*p))
                .unwrap_or_else(|| canvas_area.center());
            paint_brush_size_hardness_hud(
                stage_painter,
                center,
                opts,
                tf.effective_scale,
                canvas_area,
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        } else {
            brush_canvas.hud_preview_until = None;
        }
    }

    // 4. Dual-Ring Brush Cursor (or high-contrast crosshair when radius < 3pt)
    if !space_down
        && !alt_down
        && !has_modal
        && (resp.hovered() || brush_canvas.stroke_active)
        && let Some(hpos) = hover_pos.or(if brush_canvas.stroke_active {
            interact_pos
        } else {
            None
        })
        && canvas_area.contains(hpos)
    {
        ui.ctx().set_cursor_icon(CursorIcon::None);
        let screen_r = (opts.size_px * 0.5) * tf.effective_scale;
        if screen_r >= 3.0 {
            stage_painter.circle_stroke(
                hpos,
                screen_r + 0.5,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 180)),
            );
            stage_painter.circle_stroke(
                hpos,
                (screen_r - 0.5).max(0.5),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 220)),
            );
        } else {
            let arm = 5.0;
            let dark = Stroke::new(2.0, Color32::from_rgba_unmultiplied(0, 0, 0, 200));
            let light = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 240));
            let h_seg = [
                Pos2::new(hpos.x - arm, hpos.y),
                Pos2::new(hpos.x + arm, hpos.y),
            ];
            let v_seg = [
                Pos2::new(hpos.x, hpos.y - arm),
                Pos2::new(hpos.x, hpos.y + arm),
            ];
            stage_painter.line_segment(h_seg, dark);
            stage_painter.line_segment(v_seg, dark);
            stage_painter.line_segment(h_seg, light);
            stage_painter.line_segment(v_seg, light);
        }
    }
}

fn paint_brush_size_hardness_hud(
    painter: &egui::Painter,
    center: Pos2,
    opts: &BrushToolOptions,
    effective_scale: f32,
    canvas_area: Rect,
) {
    let r = ((opts.size_px * 0.5) * effective_scale).max(1.5);
    let hardness = opts.hardness.clamp(0.0, 1.0);
    // Soft outer feather area + inner solid core
    painter.circle_filled(center, r, Color32::from_rgba_unmultiplied(235, 64, 64, 52));
    if hardness > 0.01 {
        painter.circle_filled(
            center,
            (r * hardness).max(1.0),
            Color32::from_rgba_unmultiplied(235, 64, 64, 108),
        );
    }
    painter.circle_stroke(
        center,
        r,
        Stroke::new(1.2, Color32::from_rgba_unmultiplied(255, 92, 92, 230)),
    );

    let label = format!("{:.0} px · Hard {:.0}%", opts.size_px, hardness * 100.0);
    let galley = painter.layout_no_wrap(
        label,
        FontId::proportional(DesignTokens::TEXT_CAPTION),
        Color32::WHITE,
    );
    let pill_size = galley.size() + Vec2::new(12.0, 6.0);
    let mut pill_pos = Pos2::new(center.x + r + 10.0, center.y - pill_size.y * 0.5);
    if pill_pos.x + pill_size.x > canvas_area.right() - 6.0 {
        pill_pos.x = (center.x - r - 10.0 - pill_size.x).max(canvas_area.left() + 6.0);
    }
    pill_pos.y = pill_pos.y.clamp(
        canvas_area.top() + 6.0,
        (canvas_area.bottom() - pill_size.y - 6.0).max(canvas_area.top() + 6.0),
    );
    let bg_rect = Rect::from_min_size(pill_pos, pill_size);
    painter.rect_filled(
        bg_rect,
        4.0,
        Color32::from_rgba_unmultiplied(20, 22, 28, 225),
    );
    painter.rect_stroke(
        bg_rect,
        4.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 92, 92, 180)),
        egui::StrokeKind::Inside,
    );
    painter.galley(pill_pos + Vec2::new(6.0, 3.0), galley, Color32::WHITE);
}

fn paint_eyedropper_loupe(
    painter: &egui::Painter,
    center: Pos2,
    old_rgb: [u8; 3],
    new_rgb: [u8; 3],
) {
    let radius = 26.0_f32;
    let thickness = 6.0_f32;
    const SEGS: usize = 32;

    // Top semicircle: newly sampled color (angles -PI..=0)
    let mut top_pts = Vec::with_capacity(SEGS + 1);
    for i in 0..=SEGS {
        let a = -std::f32::consts::PI + (i as f32 / SEGS as f32) * std::f32::consts::PI;
        top_pts.push(Pos2::new(
            center.x + radius * a.cos(),
            center.y + radius * a.sin(),
        ));
    }
    painter.add(egui::Shape::Path(egui::epaint::PathShape::line(
        top_pts,
        Stroke::new(
            thickness,
            Color32::from_rgb(new_rgb[0], new_rgb[1], new_rgb[2]),
        ),
    )));

    // Bottom semicircle: original foreground color (angles 0..=PI)
    let mut bot_pts = Vec::with_capacity(SEGS + 1);
    for i in 0..=SEGS {
        let a = (i as f32 / SEGS as f32) * std::f32::consts::PI;
        bot_pts.push(Pos2::new(
            center.x + radius * a.cos(),
            center.y + radius * a.sin(),
        ));
    }
    painter.add(egui::Shape::Path(egui::epaint::PathShape::line(
        bot_pts,
        Stroke::new(
            thickness,
            Color32::from_rgb(old_rgb[0], old_rgb[1], old_rgb[2]),
        ),
    )));

    // Crisp outer & inner borders
    painter.circle_stroke(
        center,
        radius + thickness * 0.5 + 0.5,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 190)),
    );
    painter.circle_stroke(
        center,
        radius + thickness * 0.5,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 200)),
    );
    painter.circle_stroke(
        center,
        radius - thickness * 0.5,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 200)),
    );
}

/// Paints the layer mask preview overlay (`MaskViewMode::Solo` grayscale or `MaskViewMode::Rubylith`
/// translucent red) over the canvas, cached by `(doc_id, layer_id, mask_thumb_revision, mode)` so
/// stationary frames perform zero CPU sampling and zero GPU uploads.
#[allow(clippy::too_many_arguments)]
fn paint_layer_mask_view_overlay(
    ctx: &egui::Context,
    stage_painter: &egui::Painter,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    pipeline: &mut CanvasPipelineState,
    tf: ViewportTransform,
    layer_id: LayerId,
    mode: MaskViewMode,
) {
    let Some(layer) = doc.layers.iter().find(|l| l.id == layer_id && l.has_mask) else {
        return;
    };
    let cache_key = (doc.id, layer_id, layer.mask_thumb_revision, mode);
    if pipeline.mask_view_cache_key != Some(cache_key) || pipeline.mask_view_tex.is_none() {
        let rubylith = mode == MaskViewMode::Rubylith;
        if let Some((tw, th, rgba)) =
            fetch_layer_mask_preview(doc_store, doc.id, layer_id, 1024, rubylith)
            && tw > 0
            && th > 0
        {
            let img = egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &rgba);
            let tex = ctx.load_texture(
                format!(
                    "layer_mask_view_{}_{}_{}",
                    doc.id.0, layer_id.0, layer.mask_thumb_revision
                ),
                img,
                egui::TextureOptions::LINEAR,
            );
            pipeline.mask_view_tex = Some(tex);
            pipeline.mask_view_cache_key = Some(cache_key);
        }
    }
    if let Some(tex) = pipeline.mask_view_tex.as_ref() {
        stage_painter.image(
            tex.id(),
            tf.image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_selection_marching_ants(
    ctx: &egui::Context,
    stage_painter: &egui::Painter,
    canvas_area: Rect,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    tf: ViewportTransform,
    ppp: f32,
    selection_drag: Option<&SelectionDragState>,
    transform_session: Option<&TransformSession>,
) {
    let (time, focused, shift_down, alt_down) =
        ctx.input(|i| (i.time, i.focused, i.modifiers.shift, i.modifiers.alt));

    // ~8 FPS animated dash phase (0..8 pt period: 4pt white + 4pt black).
    let phase = ((time * 8.0).floor() as i64).rem_euclid(8) as f32;
    let stroke_w = 1.0 / ppp.clamp(0.5, 4.0);
    let clip = canvas_area.expand(4.0);
    let snap = |v: f32| (v * ppp).round() / ppp + 0.5 / ppp;

    let paint_ant_segment = |p0_img: Vec2, p1_img: Vec2| {
        let s0 = tf.image_to_screen_pos(p0_img);
        let s1 = tf.image_to_screen_pos(p1_img);
        if (s0.x < clip.left() && s1.x < clip.left())
            || (s0.x > clip.right() && s1.x > clip.right())
            || (s0.y < clip.top() && s1.y < clip.top())
            || (s0.y > clip.bottom() && s1.y > clip.bottom())
        {
            return;
        }
        let a = Pos2::new(snap(s0.x), snap(s0.y));
        let b = Pos2::new(snap(s1.x), snap(s1.y));
        let delta = b - a;
        let len = delta.length();
        if len < 0.25 {
            return;
        }
        stage_painter.line_segment([a, b], Stroke::new(stroke_w, Color32::BLACK));

        let dir = delta / len;
        let period = 8.0_f32;
        let dash = 4.0_f32;
        let white_stroke = Stroke::new(stroke_w, Color32::WHITE);
        let mut cursor = -((a.x + a.y - phase).rem_euclid(period));
        while cursor < len {
            let t0 = cursor.max(0.0);
            let t1 = (cursor + dash).min(len);
            if t1 > t0 {
                stage_painter.line_segment([a + dir * t0, a + dir * t1], white_stroke);
            }
            cursor += period;
        }
    };

    let move_offset = match selection_drag {
        Some(
            SelectionDragState::MoveSelection { dx, dy, .. }
            | SelectionDragState::PendingMoveCommit { dx, dy, .. },
        ) => Vec2::new(*dx as f32, *dy as f32),
        _ => Vec2::ZERO,
    };

    let live_xform = transform_session
        .filter(|s| s.doc_id == doc.id)
        .and_then(|s| CompiledTransform::compile(&s.to_transform_spec()).ok());

    if doc.selection.is_some()
        && let Some(contours) = doc_store
            .read()
            .ok()
            .and_then(|s| s.get(doc.id).map(|d| d.selection_contours()))
    {
        for &(p0, p1) in contours.iter() {
            let (q0, q1) = if let Some(compiled) = &live_xform {
                let Some(t0) = compiled.forward(f64::from(p0[0]), f64::from(p0[1])) else {
                    continue;
                };
                let Some(t1) = compiled.forward(f64::from(p1[0]), f64::from(p1[1])) else {
                    continue;
                };
                (
                    Vec2::new(t0[0] as f32, t0[1] as f32),
                    Vec2::new(t1[0] as f32, t1[1] as f32),
                )
            } else {
                (
                    Vec2::new(p0[0], p0[1]) + move_offset,
                    Vec2::new(p1[0], p1[1]) + move_offset,
                )
            };
            paint_ant_segment(q0, q1);
        }
        if focused {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    if let Some(drag @ SelectionDragState::Create { tool, .. }) = selection_drag
        && let Some([x0, y0, x1, y1]) = drag.preview_rect(shift_down, alt_down)
        && x1 > x0
        && y1 > y0
    {
        let (fx0, fy0, fx1, fy1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
        match tool {
            EditorTool::SelectEllipse => {
                let cx = (fx0 + fx1) * 0.5;
                let cy = (fy0 + fy1) * 0.5;
                let rx = (fx1 - fx0) * 0.5;
                let ry = (fy1 - fy0) * 0.5;
                const STEPS: usize = 64;
                for i in 0..STEPS {
                    let a0 = (i as f32 / STEPS as f32) * std::f32::consts::TAU;
                    let a1 = ((i + 1) as f32 / STEPS as f32) * std::f32::consts::TAU;
                    paint_ant_segment(
                        Vec2::new(cx + rx * a0.cos(), cy + ry * a0.sin()),
                        Vec2::new(cx + rx * a1.cos(), cy + ry * a1.sin()),
                    );
                }
            }
            _ => {
                let tl = Vec2::new(fx0, fy0);
                let tr = Vec2::new(fx1, fy0);
                let br = Vec2::new(fx1, fy1);
                let bl = Vec2::new(fx0, fy1);
                paint_ant_segment(tl, tr);
                paint_ant_segment(tr, br);
                paint_ant_segment(br, bl);
                paint_ant_segment(bl, tl);
            }
        }
    }

    let paint_contrast_polyline = |pts: &[[f32; 2]], close: bool| {
        if pts.len() < 2 {
            return;
        }
        let mut screen_pts: Vec<Pos2> = pts.iter().map(|&p| img_to_screen(tf, p)).collect();
        if close && let Some(&first) = screen_pts.first() {
            screen_pts.push(first);
        }
        for w in screen_pts.windows(2) {
            stage_painter.line_segment([w[0], w[1]], Stroke::new(2.0, Color32::BLACK));
            stage_painter.line_segment([w[0], w[1]], Stroke::new(1.0, Color32::WHITE));
        }
    };

    let paint_anchor_dot = |img_pt: [f32; 2], highlight_close: bool| {
        let p = img_to_screen(tf, img_pt);
        if highlight_close {
            stage_painter.circle_stroke(p, 6.0, Stroke::new(2.0, Color32::BLACK));
            stage_painter.circle_stroke(p, 6.0, Stroke::new(1.2, Color32::from_rgb(80, 220, 255)));
        }
        let r = Rect::from_center_size(p, Vec2::splat(5.0));
        stage_painter.rect_filled(r, 0.0, Color32::WHITE);
        stage_painter.rect_stroke(
            r,
            0.0,
            Stroke::new(1.0, Color32::BLACK),
            egui::StrokeKind::Outside,
        );
    };

    match selection_drag {
        Some(SelectionDragState::Lasso { points, .. }) => {
            paint_contrast_polyline(points, true);
        }
        Some(SelectionDragState::PolyLasso {
            points, cursor_px, ..
        }) => {
            paint_contrast_polyline(points, false);
            if let Some(&last) = points.last() {
                paint_contrast_polyline(&[last, *cursor_px], false);
            }
            let cur_screen = img_to_screen(tf, *cursor_px);
            for (i, &p) in points.iter().enumerate() {
                let first_s = img_to_screen(tf, p);
                let close_ring = i == 0 && points.len() >= 3 && cur_screen.distance(first_s) <= 9.0;
                paint_anchor_dot(p, close_ring);
            }
        }
        Some(SelectionDragState::MagneticLasso {
            anchors,
            committed_segments,
            preview_segment,
            cursor_px,
            ..
        }) => {
            for seg in committed_segments {
                paint_contrast_polyline(seg, false);
            }
            paint_contrast_polyline(preview_segment, false);
            let cur_screen = img_to_screen(tf, *cursor_px);
            let total_pts: usize =
                committed_segments.iter().map(Vec::len).sum::<usize>() + preview_segment.len();
            for (i, &a) in anchors.iter().enumerate() {
                let a_screen = img_to_screen(tf, a);
                let close_ring = i == 0 && total_pts >= 3 && cur_screen.distance(a_screen) <= 9.0;
                paint_anchor_dot(a, close_ring);
            }
        }
        _ => {}
    }
}

fn paint_grid_overlay(
    stage_painter: &egui::Painter,
    canvas_area: Rect,
    doc: &DocumentSummary,
    tf: ViewportTransform,
    state: &EditorState,
) {
    let doc_rect = tf.image_rect;
    let visible_doc = doc_rect.intersect(canvas_area);
    if !visible_doc.is_positive() {
        return;
    }

    let zoom = tf.effective_scale;
    let major_px = state.grid_spacing_px.max(4) as f32;
    let major_pt = major_px * zoom;
    if major_pt < 5.0 {
        return;
    }

    let [r, g, b] = state.grid_color;
    let major_alpha = ((f32::from(state.grid_opacity_pct.clamp(5, 100)) / 100.0) * 255.0)
        .round()
        .clamp(12.0, 255.0) as u8;
    let minor_alpha = ((f32::from(major_alpha)) * 0.45).round().clamp(8.0, 255.0) as u8;
    let major_col = Color32::from_rgba_unmultiplied(r, g, b, major_alpha);
    let minor_col = Color32::from_rgba_unmultiplied(r, g, b, minor_alpha);
    let major_stroke = Stroke::new(1.0, major_col);
    let minor_stroke = Stroke::new(1.0, minor_col);

    let tl_px = tf.screen_to_image_px(visible_doc.left_top());
    let br_px = tf.screen_to_image_px(visible_doc.right_bottom());
    let min_x = tl_px.x.max(0.0);
    let max_x = br_px.x.min(doc.width as f32);
    let min_y = tl_px.y.max(0.0);
    let max_y = br_px.y.min(doc.height as f32);

    let subdiv = state.grid_subdivisions.clamp(1, 16);
    let minor_px = major_px / f32::from(subdiv);
    let draw_minor = subdiv > 1 && (minor_px * zoom) >= 5.0;

    match state.grid_style {
        GridStyle::Dots => {
            let step_px = if draw_minor { minor_px } else { major_px };
            let i0 = (min_x / step_px).ceil().max(1.0) as i64;
            let i1 = (max_x / step_px).floor() as i64;
            let j0 = (min_y / step_px).ceil().max(1.0) as i64;
            let j1 = (max_y / step_px).floor() as i64;
            let count_x = (i1 - i0 + 1).max(0) as u64;
            let count_y = (j1 - j0 + 1).max(0) as u64;
            let use_major_only = count_x.saturating_mul(count_y) > 8_000;
            let eff_step = if use_major_only { major_px } else { step_px };
            let ix0 = (min_x / eff_step).ceil().max(1.0) as i64;
            let ix1 = (max_x / eff_step).floor() as i64;
            let iy0 = (min_y / eff_step).ceil().max(1.0) as i64;
            let iy1 = (max_y / eff_step).floor() as i64;
            if ((ix1 - ix0 + 1).max(0) as u64).saturating_mul((iy1 - iy0 + 1).max(0) as u64)
                <= 10_000
            {
                let sub_i64 = i64::from(subdiv);
                for ix in ix0..=ix1 {
                    let x_px = ix as f32 * eff_step;
                    if x_px >= doc.width as f32 {
                        break;
                    }
                    let sx = tf.image_to_screen_pos(Vec2::new(x_px, 0.0)).x;
                    let is_major_x = use_major_only || !draw_minor || ix % sub_i64 == 0;
                    for iy in iy0..=iy1 {
                        let y_px = iy as f32 * eff_step;
                        if y_px >= doc.height as f32 {
                            break;
                        }
                        let sy = tf.image_to_screen_pos(Vec2::new(0.0, y_px)).y;
                        let is_major =
                            is_major_x && (use_major_only || !draw_minor || iy % sub_i64 == 0);
                        let sz = if is_major { 2.0 } else { 1.2 };
                        let col = if is_major { major_col } else { minor_col };
                        stage_painter.rect_filled(
                            Rect::from_center_size(Pos2::new(sx, sy), Vec2::splat(sz)),
                            0.0,
                            col,
                        );
                    }
                }
            }
        }
        GridStyle::Lines | GridStyle::Dashed => {
            let dashed = state.grid_style == GridStyle::Dashed;
            // Draw minor subdivision lines first so major lines render crisply on top
            if draw_minor {
                let sub_i64 = i64::from(subdiv);
                let ix0 = (min_x / minor_px).ceil().max(1.0) as i64;
                let ix1 = (max_x / minor_px).floor() as i64;
                for ix in ix0..=ix1 {
                    if ix % sub_i64 == 0 {
                        continue;
                    }
                    let x_px = ix as f32 * minor_px;
                    if x_px >= doc.width as f32 {
                        break;
                    }
                    let sx = tf.image_to_screen_pos(Vec2::new(x_px, 0.0)).x;
                    let a = Pos2::new(sx, visible_doc.top());
                    let b = Pos2::new(sx, visible_doc.bottom());
                    if dashed {
                        paint_dashed_segment(stage_painter, a, b, 2.0, 6.0, minor_stroke);
                    } else {
                        stage_painter.line_segment([a, b], minor_stroke);
                    }
                }
                let iy0 = (min_y / minor_px).ceil().max(1.0) as i64;
                let iy1 = (max_y / minor_px).floor() as i64;
                for iy in iy0..=iy1 {
                    if iy % sub_i64 == 0 {
                        continue;
                    }
                    let y_px = iy as f32 * minor_px;
                    if y_px >= doc.height as f32 {
                        break;
                    }
                    let sy = tf.image_to_screen_pos(Vec2::new(0.0, y_px)).y;
                    let a = Pos2::new(visible_doc.left(), sy);
                    let b = Pos2::new(visible_doc.right(), sy);
                    if dashed {
                        paint_dashed_segment(stage_painter, a, b, 2.0, 6.0, minor_stroke);
                    } else {
                        stage_painter.line_segment([a, b], minor_stroke);
                    }
                }
            }

            // Major grid lines
            let ix0 = (min_x / major_px).ceil().max(1.0) as i64;
            let ix1 = (max_x / major_px).floor() as i64;
            for ix in ix0..=ix1 {
                let x_px = ix as f32 * major_px;
                if x_px >= doc.width as f32 {
                    break;
                }
                let sx = tf.image_to_screen_pos(Vec2::new(x_px, 0.0)).x;
                let a = Pos2::new(sx, visible_doc.top());
                let b = Pos2::new(sx, visible_doc.bottom());
                if dashed {
                    paint_dashed_segment(stage_painter, a, b, 4.0, 4.0, major_stroke);
                } else {
                    stage_painter.line_segment([a, b], major_stroke);
                }
            }
            let iy0 = (min_y / major_px).ceil().max(1.0) as i64;
            let iy1 = (max_y / major_px).floor() as i64;
            for iy in iy0..=iy1 {
                let y_px = iy as f32 * major_px;
                if y_px >= doc.height as f32 {
                    break;
                }
                let sy = tf.image_to_screen_pos(Vec2::new(0.0, y_px)).y;
                let a = Pos2::new(visible_doc.left(), sy);
                let b = Pos2::new(visible_doc.right(), sy);
                if dashed {
                    paint_dashed_segment(stage_painter, a, b, 4.0, 4.0, major_stroke);
                } else {
                    stage_painter.line_segment([a, b], major_stroke);
                }
            }
        }
    }
}

fn sync_diagnostics_slot(
    diag_slot: &DiagnosticsSlot,
    pipeline: &CanvasPipelineState,
    percentiles: (f32, f32, f32),
) {
    let tel = pipeline.worker.telemetry();
    if let Ok(mut diag) = diag_slot.lock() {
        diag.cpu_cache_tiles = tel.cpu_cache_tiles;
        diag.cpu_cache_bytes = tel.cpu_cache_bytes;
        diag.cpu_cache_hits = tel.cpu_cache_hits;
        diag.cpu_cache_misses = tel.cpu_cache_misses;
        diag.composite_tiles_computed = tel.composite_tiles_computed;
        diag.last_composite_ms = tel.last_composite_ms;
        diag.pending_jobs = tel.pending_jobs;
        diag.cancelled_jobs = tel.cancelled_jobs;
        diag.gpu_tile_count = pipeline.gpu_pool.cached_count();
        diag.gpu_tile_bytes = pipeline.gpu_pool.estimated_gpu_bytes();
        diag.gpu_uploads = pipeline.gpu_uploads_total;
        diag.gpu_uploaded_bytes = pipeline.gpu_uploaded_bytes_total;
        diag.gpu_uploads_last_frame = pipeline.gpu_uploads_last_frame;
        diag.idle_gpu_uploads = pipeline.idle_gpu_uploads_total;
        diag.pan = pipeline.last_pan;
        diag.zoom = pipeline.last_zoom;
        diag.gpu_cache_hits = pipeline.gpu_cache_hits_total;
        diag.gpu_cache_misses = pipeline.gpu_cache_misses_total;
        diag.frame_time_ms_p50 = percentiles.0;
        diag.frame_time_ms_p95 = percentiles.1;
        diag.frame_time_ms_p99 = percentiles.2;
    }
}

fn choose_ruler_step(zoom: f32) -> f32 {
    let min_pt = 48.0;
    let candidates = [10.0, 25.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0];
    for &c in &candidates {
        if c * zoom >= min_pt {
            return c;
        }
    }
    4000.0
}

#[allow(clippy::too_many_arguments)]
fn paint_rulers(
    painter: &egui::Painter,
    avail: Rect,
    doc_rect: Rect,
    zoom: f32,
    bg: Color32,
    border: Color32,
    text_col: Color32,
    accent: Color32,
    hover_pos: Option<Pos2>,
) {
    let top_r = Rect::from_min_max(
        Pos2::new(avail.left() + RULER_THICKNESS, avail.top()),
        Pos2::new(avail.right(), avail.top() + RULER_THICKNESS),
    );
    let left_r = Rect::from_min_max(
        Pos2::new(avail.left(), avail.top() + RULER_THICKNESS),
        Pos2::new(avail.left() + RULER_THICKNESS, avail.bottom()),
    );
    let corner_r = Rect::from_min_size(avail.left_top(), Vec2::splat(RULER_THICKNESS));

    painter.rect_filled(top_r, 0.0, bg);
    painter.rect_filled(left_r, 0.0, bg);
    painter.rect_filled(corner_r, 0.0, bg);

    let stroke = Stroke::new(1.0, border);
    painter.line_segment([top_r.left_bottom(), top_r.right_bottom()], stroke);
    painter.line_segment([left_r.right_top(), left_r.right_bottom()], stroke);

    let step = choose_ruler_step(zoom);
    let font = FontId::proportional(9.5);

    // Top horizontal ticks
    let start_x = (((top_r.left() - doc_rect.left()) / zoom) / step).floor() * step;
    let end_x = (((top_r.right() - doc_rect.left()) / zoom) / step).ceil() * step;
    let mut x = start_x;
    while x <= end_x {
        let sx = doc_rect.left() + x * zoom;
        if sx >= top_r.left() && sx <= top_r.right() {
            painter.line_segment(
                [
                    Pos2::new(sx, top_r.bottom() - 7.0),
                    Pos2::new(sx, top_r.bottom()),
                ],
                stroke,
            );
            painter.text(
                Pos2::new(sx + 2.0, top_r.top() + 2.0),
                Align2::LEFT_TOP,
                format!("{}", x as i32),
                font.clone(),
                text_col,
            );
        }
        x += step;
    }

    // Left vertical ticks
    let start_y = (((left_r.top() - doc_rect.top()) / zoom) / step).floor() * step;
    let end_y = (((left_r.bottom() - doc_rect.top()) / zoom) / step).ceil() * step;
    let mut y = start_y;
    while y <= end_y {
        let sy = doc_rect.top() + y * zoom;
        if sy >= left_r.top() && sy <= left_r.bottom() {
            painter.line_segment(
                [
                    Pos2::new(left_r.right() - 7.0, sy),
                    Pos2::new(left_r.right(), sy),
                ],
                stroke,
            );
            painter.text(
                Pos2::new(left_r.left() + 2.0, sy + 1.0),
                Align2::LEFT_TOP,
                format!("{}", y as i32),
                font.clone(),
                text_col,
            );
        }
        y += step;
    }

    // Live cursor position indicator ticks on top & left rulers
    if let Some(pos) = hover_pos {
        let cursor_stroke = Stroke::new(1.2, accent);
        if pos.x >= top_r.left() && pos.x <= top_r.right() {
            painter.line_segment(
                [
                    Pos2::new(pos.x, top_r.top()),
                    Pos2::new(pos.x, top_r.bottom()),
                ],
                cursor_stroke,
            );
        }
        if pos.y >= left_r.top() && pos.y <= left_r.bottom() {
            painter.line_segment(
                [
                    Pos2::new(left_r.left(), pos.y),
                    Pos2::new(left_r.right(), pos.y),
                ],
                cursor_stroke,
            );
        }
    }
}

const CROP_HANDLE_SIZE_PT: f32 = 8.0;
const CROP_HANDLE_HIT_RADIUS_PT: f32 = 9.0;

fn crop_rect_to_screen(tf: ViewportTransform, rect: [i32; 4]) -> Rect {
    let p0 = tf.image_to_screen_pos(Vec2::new(rect[0] as f32, rect[1] as f32));
    let p1 = tf.image_to_screen_pos(Vec2::new(rect[2] as f32, rect[3] as f32));
    Rect::from_min_max(p0, p1)
}

fn crop_handle_positions(crop_sr: Rect) -> [(CropHandle, Pos2); 8] {
    let cx = crop_sr.center().x;
    let cy = crop_sr.center().y;
    // Corners first so hit-testing gives corners priority over edge midpoints on small rects
    [
        (CropHandle::TopLeft, crop_sr.left_top()),
        (CropHandle::TopRight, crop_sr.right_top()),
        (CropHandle::BottomRight, crop_sr.right_bottom()),
        (CropHandle::BottomLeft, crop_sr.left_bottom()),
        (CropHandle::Top, Pos2::new(cx, crop_sr.top())),
        (CropHandle::Right, Pos2::new(crop_sr.right(), cy)),
        (CropHandle::Bottom, Pos2::new(cx, crop_sr.bottom())),
        (CropHandle::Left, Pos2::new(crop_sr.left(), cy)),
    ]
}

fn hit_test_crop_handle(crop_sr: Rect, pos: Pos2) -> Option<CropHandle> {
    for (handle, hpos) in crop_handle_positions(crop_sr) {
        if (pos.x - hpos.x).abs() <= CROP_HANDLE_HIT_RADIUS_PT
            && (pos.y - hpos.y).abs() <= CROP_HANDLE_HIT_RADIUS_PT
        {
            return Some(handle);
        }
    }
    None
}

fn crop_handle_cursor(handle: CropHandle) -> CursorIcon {
    match handle {
        CropHandle::TopLeft | CropHandle::BottomRight => CursorIcon::ResizeNwSe,
        CropHandle::TopRight | CropHandle::BottomLeft => CursorIcon::ResizeNeSw,
        CropHandle::Top | CropHandle::Bottom => CursorIcon::ResizeVertical,
        CropHandle::Left | CropHandle::Right => CursorIcon::ResizeHorizontal,
    }
}

fn compute_crop_draw_rect(
    start_px: [i32; 2],
    cur_px: [i32; 2],
    cw: i32,
    ch: i32,
    ratio_opt: Option<f32>,
) -> [i32; 4] {
    let sx = start_px[0].clamp(0, cw);
    let sy = start_px[1].clamp(0, ch);
    let cx = cur_px[0].clamp(0, cw);
    let cy = cur_px[1].clamp(0, ch);
    let dx = cx - sx;
    let dy = cy - sy;

    if let Some(r) = ratio_opt.filter(|r| r.is_finite() && *r > 0.0) {
        let sign_x = if dx < 0 { -1 } else { 1 };
        let sign_y = if dy < 0 { -1 } else { 1 };
        let max_w = if sign_x < 0 { sx } else { cw - sx }.max(1) as f32;
        let max_h = if sign_y < 0 { sy } else { ch - sy }.max(1) as f32;
        let adx = (dx.abs().max(1)) as f32;
        let ady = (dy.abs().max(1)) as f32;
        let (mut w, mut h) = if adx / r >= ady {
            (adx, adx / r)
        } else {
            (ady * r, ady)
        };
        if w > max_w {
            w = max_w;
            h = w / r;
        }
        if h > max_h {
            h = max_h;
            w = h * r;
        }
        let wi = (w.round() as i32).clamp(1, max_w as i32);
        let hi = (h.round() as i32).clamp(1, max_h as i32);
        let ex = sx + sign_x * wi;
        let ey = sy + sign_y * hi;
        [sx.min(ex), sy.min(ey), sx.max(ex), sy.max(ey)]
    } else {
        let mut x0 = sx.min(cx);
        let mut y0 = sy.min(cy);
        let mut x1 = sx.max(cx);
        let mut y1 = sy.max(cy);
        if x1 <= x0 {
            if x0 < cw {
                x1 = x0 + 1;
            } else {
                x0 = (cw - 1).max(0);
                x1 = cw;
            }
        }
        if y1 <= y0 {
            if y0 < ch {
                y1 = y0 + 1;
            } else {
                y0 = (ch - 1).max(0);
                y1 = ch;
            }
        }
        [x0, y0, x1, y1]
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_crop_resize_rect(
    handle: CropHandle,
    start_px: [i32; 2],
    start_rect: [i32; 4],
    cur_px: [i32; 2],
    cw: i32,
    ch: i32,
    ratio_opt: Option<f32>,
    state: &EditorState,
    doc: &DocumentSummary,
    pt_per_px: f32,
) -> [i32; 4] {
    let [sx0, sy0, sx1, sy1] = start_rect;
    let delta_x = cur_px[0] - start_px[0];
    let delta_y = cur_px[1] - start_px[1];
    let mut mx = match handle {
        CropHandle::Left | CropHandle::TopLeft | CropHandle::BottomLeft => {
            (sx0 + delta_x).clamp(0, cw)
        }
        CropHandle::Right | CropHandle::TopRight | CropHandle::BottomRight => {
            (sx1 + delta_x).clamp(0, cw)
        }
        CropHandle::Top | CropHandle::Bottom => cur_px[0].clamp(0, cw),
    };
    let mut my = match handle {
        CropHandle::Top | CropHandle::TopLeft | CropHandle::TopRight => {
            (sy0 + delta_y).clamp(0, ch)
        }
        CropHandle::Bottom | CropHandle::BottomLeft | CropHandle::BottomRight => {
            (sy1 + delta_y).clamp(0, ch)
        }
        CropHandle::Left | CropHandle::Right => cur_px[1].clamp(0, ch),
    };

    if state.snap_enabled {
        let tol_px = (f32::from(state.snap_tolerance_pt.max(2)) / pt_per_px.max(1e-4)).max(1.0);
        let grid_step = if state.snap_to_grid && state.show_grid {
            Some(effective_grid_snap_step(state, pt_per_px))
        } else {
            None
        };
        if matches!(
            handle,
            CropHandle::Left
                | CropHandle::Right
                | CropHandle::TopLeft
                | CropHandle::TopRight
                | CropHandle::BottomLeft
                | CropHandle::BottomRight
        ) {
            let x_targets =
                collect_axis_targets(state, doc, GuideOrientation::Vertical, None, None);
            let (dx, _) = snap_axis_anchors(
                &[mx as f32],
                &x_targets,
                grid_step,
                tol_px,
                GuideOrientation::Vertical,
            );
            mx = (mx as f32 + dx).round().clamp(0.0, cw as f32) as i32;
        }
        if matches!(
            handle,
            CropHandle::Top
                | CropHandle::Bottom
                | CropHandle::TopLeft
                | CropHandle::TopRight
                | CropHandle::BottomLeft
                | CropHandle::BottomRight
        ) {
            let y_targets =
                collect_axis_targets(state, doc, GuideOrientation::Horizontal, None, None);
            let (dy, _) = snap_axis_anchors(
                &[my as f32],
                &y_targets,
                grid_step,
                tol_px,
                GuideOrientation::Horizontal,
            );
            my = (my as f32 + dy).round().clamp(0.0, ch as f32) as i32;
        }
    }

    if let Some(r) = ratio_opt.filter(|r| r.is_finite() && *r > 0.0) {
        match handle {
            CropHandle::TopLeft
            | CropHandle::TopRight
            | CropHandle::BottomRight
            | CropHandle::BottomLeft => {
                let (ox, oy, sign_x, sign_y) = match handle {
                    CropHandle::TopLeft => (sx1, sy1, -1, -1),
                    CropHandle::TopRight => (sx0, sy1, 1, -1),
                    CropHandle::BottomRight => (sx0, sy0, 1, 1),
                    CropHandle::BottomLeft => (sx1, sy0, -1, 1),
                    _ => unreachable!(),
                };
                let max_w = if sign_x < 0 { ox } else { cw - ox }.max(1) as f32;
                let max_h = if sign_y < 0 { oy } else { ch - oy }.max(1) as f32;
                let raw_w = ((mx - ox) * sign_x).max(1) as f32;
                let raw_h = ((my - oy) * sign_y).max(1) as f32;
                let (mut w, mut h) = if raw_w / r >= raw_h {
                    (raw_w, raw_w / r)
                } else {
                    (raw_h * r, raw_h)
                };
                if w > max_w {
                    w = max_w;
                    h = w / r;
                }
                if h > max_h {
                    h = max_h;
                    w = h * r;
                }
                let wi = (w.round() as i32).clamp(1, max_w as i32);
                let hi = (h.round() as i32).clamp(1, max_h as i32);
                let ex = ox + sign_x * wi;
                let ey = oy + sign_y * hi;
                return [ox.min(ex), oy.min(ey), ox.max(ex), oy.max(ey)];
            }
            CropHandle::Left | CropHandle::Right => {
                let (ox, sign_x) = if handle == CropHandle::Left {
                    (sx1, -1)
                } else {
                    (sx0, 1)
                };
                let max_w = if sign_x < 0 { ox } else { cw - ox }.max(1) as f32;
                let mut w = (((mx - ox) * sign_x).max(1) as f32).min(max_w);
                let mut h = w / r;
                if h > ch as f32 {
                    h = ch as f32;
                    w = (h * r).min(max_w);
                }
                let wi = (w.round() as i32).clamp(1, max_w as i32);
                let hi = (h.round() as i32).clamp(1, ch);
                let ex = ox + sign_x * wi;
                let cy = (sy0 + sy1) as f32 * 0.5;
                let y0 = (cy - hi as f32 * 0.5).round() as i32;
                let y0 = y0.clamp(0, (ch - hi).max(0));
                return [ox.min(ex), y0, ox.max(ex), y0 + hi];
            }
            CropHandle::Top | CropHandle::Bottom => {
                let (oy, sign_y) = if handle == CropHandle::Top {
                    (sy1, -1)
                } else {
                    (sy0, 1)
                };
                let max_h = if sign_y < 0 { oy } else { ch - oy }.max(1) as f32;
                let mut h = (((my - oy) * sign_y).max(1) as f32).min(max_h);
                let mut w = h * r;
                if w > cw as f32 {
                    w = cw as f32;
                    h = (w / r).min(max_h);
                }
                let wi = (w.round() as i32).clamp(1, cw);
                let hi = (h.round() as i32).clamp(1, max_h as i32);
                let ey = oy + sign_y * hi;
                let cx = (sx0 + sx1) as f32 * 0.5;
                let x0 = (cx - wi as f32 * 0.5).round() as i32;
                let x0 = x0.clamp(0, (cw - wi).max(0));
                return [x0, oy.min(ey), x0 + wi, oy.max(ey)];
            }
        }
    }

    let mut x0 = sx0;
    let mut y0 = sy0;
    let mut x1 = sx1;
    let mut y1 = sy1;
    match handle {
        CropHandle::TopLeft => {
            x0 = mx.clamp(0, sx1 - 1);
            y0 = my.clamp(0, sy1 - 1);
        }
        CropHandle::Top => {
            y0 = my.clamp(0, sy1 - 1);
        }
        CropHandle::TopRight => {
            x1 = mx.clamp(sx0 + 1, cw);
            y0 = my.clamp(0, sy1 - 1);
        }
        CropHandle::Right => {
            x1 = mx.clamp(sx0 + 1, cw);
        }
        CropHandle::BottomRight => {
            x1 = mx.clamp(sx0 + 1, cw);
            y1 = my.clamp(sy0 + 1, ch);
        }
        CropHandle::Bottom => {
            y1 = my.clamp(sy0 + 1, ch);
        }
        CropHandle::BottomLeft => {
            x0 = mx.clamp(0, sx1 - 1);
            y1 = my.clamp(sy0 + 1, ch);
        }
        CropHandle::Left => {
            x0 = mx.clamp(0, sx1 - 1);
        }
    }
    [x0, y0, x1, y1]
}

#[allow(clippy::too_many_arguments)]
fn handle_crop_input(
    ui: &Ui,
    resp: &egui::Response,
    canvas_area: Rect,
    state: &EditorState,
    doc: &DocumentSummary,
    tf: ViewportTransform,
    pt_per_px: f32,
    space_down: bool,
    shift_down: bool,
    has_modal: bool,
    guide_dragging: bool,
    crop_tool: &mut CropToolState,
) {
    let cw = doc.width.max(1) as i32;
    let ch = doc.height.max(1) as i32;
    let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let hover_pos = ui.input(|i| i.pointer.hover_pos());
    let pointer_pos = ui.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()));

    if space_down || has_modal || guide_dragging {
        if !primary_down {
            crop_tool.drag = None;
        }
        return;
    }

    // Hover cursor feedback when not actively dragging
    if crop_tool.drag.is_none()
        && resp.hovered()
        && let Some(pos) = hover_pos
        && canvas_area.contains(pos)
    {
        if let Some(rect) = crop_tool.rect {
            let crop_sr = crop_rect_to_screen(tf, rect);
            if let Some(handle) = hit_test_crop_handle(crop_sr, pos) {
                ui.ctx().set_cursor_icon(crop_handle_cursor(handle));
            } else if crop_sr.contains(pos) {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            } else if tf.image_rect.contains(pos) {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
        } else if tf.image_rect.contains(pos) {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
    }

    // Start a drag session on primary press inside canvas_area
    if crop_tool.drag.is_none()
        && resp.hovered()
        && primary_pressed
        && let Some(pos) = ui
            .input(|i| {
                i.pointer
                    .press_origin()
                    .or_else(|| i.pointer.interact_pos())
            })
            .filter(|p| canvas_area.contains(*p))
    {
        let ip = tf.screen_to_image_px(pos);
        let px = [ip.x.round() as i32, ip.y.round() as i32];
        if let Some(rect) = crop_tool.rect {
            let crop_sr = crop_rect_to_screen(tf, rect);
            if let Some(handle) = hit_test_crop_handle(crop_sr, pos) {
                crop_tool.drag = Some(CropDragSession::Resize {
                    handle,
                    start_px: px,
                    start_rect: rect,
                });
            } else if crop_sr.contains(pos) {
                crop_tool.drag = Some(CropDragSession::Move {
                    start_px: px,
                    start_rect: rect,
                });
            } else if tf.image_rect.contains(pos) {
                crop_tool.drag = Some(CropDragSession::DrawNew {
                    start_screen: pos,
                    start_px: [px[0].clamp(0, cw), px[1].clamp(0, ch)],
                    dragged: false,
                });
            }
        } else if tf.image_rect.contains(pos) {
            crop_tool.drag = Some(CropDragSession::DrawNew {
                start_screen: pos,
                start_px: [px[0].clamp(0, cw), px[1].clamp(0, ch)],
                dragged: false,
            });
        }
    }

    // Update or finish active drag session
    if let Some(session) = crop_tool.drag {
        match session {
            CropDragSession::DrawNew {
                start_screen,
                start_px,
                mut dragged,
            } => {
                if primary_down {
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    if let Some(cur_screen) = pointer_pos {
                        if (cur_screen - start_screen).length() >= 3.0 {
                            dragged = true;
                        }
                        if dragged {
                            let ip = tf.screen_to_image_px(cur_screen);
                            let cur_px = [ip.x.round() as i32, ip.y.round() as i32];
                            let eff_ratio = crop_tool
                                .active_ratio_lock()
                                .or_else(|| shift_down.then_some(1.0));
                            let r = compute_crop_draw_rect(start_px, cur_px, cw, ch, eff_ratio);
                            crop_tool.rect = Some(r);
                            crop_tool.sync_binding_from_rect();
                        }
                    }
                    crop_tool.drag = Some(CropDragSession::DrawNew {
                        start_screen,
                        start_px,
                        dragged,
                    });
                } else {
                    if !dragged && crop_tool.rect.is_none() {
                        crop_tool.set_full_canvas(doc.width, doc.height);
                    }
                    crop_tool.drag = None;
                }
            }
            CropDragSession::Move {
                start_px,
                start_rect,
            } => {
                if primary_down {
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    if let Some(cur_screen) = pointer_pos {
                        let ip = tf.screen_to_image_px(cur_screen);
                        let cur_px = [ip.x.round() as i32, ip.y.round() as i32];
                        let w = (start_rect[2] - start_rect[0]).max(1);
                        let h = (start_rect[3] - start_rect[1]).max(1);
                        let mut nx0 = start_rect[0] + (cur_px[0] - start_px[0]);
                        let mut ny0 = start_rect[1] + (cur_px[1] - start_px[1]);

                        if state.snap_enabled {
                            let tol_px = (f32::from(state.snap_tolerance_pt.max(2))
                                / pt_per_px.max(1e-4))
                            .max(1.0);
                            let grid_step = if state.snap_to_grid && state.show_grid {
                                Some(effective_grid_snap_step(state, pt_per_px))
                            } else {
                                None
                            };
                            let x_targets = collect_axis_targets(
                                state,
                                doc,
                                GuideOrientation::Vertical,
                                None,
                                None,
                            );
                            let y_targets = collect_axis_targets(
                                state,
                                doc,
                                GuideOrientation::Horizontal,
                                None,
                                None,
                            );
                            let x_anchors =
                                [nx0 as f32, nx0 as f32 + w as f32 * 0.5, (nx0 + w) as f32];
                            let y_anchors =
                                [ny0 as f32, ny0 as f32 + h as f32 * 0.5, (ny0 + h) as f32];
                            let (sdx, _) = snap_axis_anchors(
                                &x_anchors,
                                &x_targets,
                                grid_step,
                                tol_px,
                                GuideOrientation::Vertical,
                            );
                            let (sdy, _) = snap_axis_anchors(
                                &y_anchors,
                                &y_targets,
                                grid_step,
                                tol_px,
                                GuideOrientation::Horizontal,
                            );
                            nx0 = (nx0 as f32 + sdx).round() as i32;
                            ny0 = (ny0 as f32 + sdy).round() as i32;
                        }

                        nx0 = nx0.clamp(0, (cw - w).max(0));
                        ny0 = ny0.clamp(0, (ch - h).max(0));
                        crop_tool.rect = Some([nx0, ny0, nx0 + w, ny0 + h]);
                    }
                } else {
                    crop_tool.drag = None;
                }
            }
            CropDragSession::Resize {
                handle,
                start_px,
                start_rect,
            } => {
                if primary_down {
                    ui.ctx().set_cursor_icon(crop_handle_cursor(handle));
                    if let Some(cur_screen) = pointer_pos {
                        let ip = tf.screen_to_image_px(cur_screen);
                        let cur_px = [ip.x.round() as i32, ip.y.round() as i32];
                        let start_w = (start_rect[2] - start_rect[0]).max(1) as f32;
                        let start_h = (start_rect[3] - start_rect[1]).max(1) as f32;
                        let w_locked = crop_tool.binding.locks.is_locked(SizeField::Width);
                        let h_locked = crop_tool.binding.locks.is_locked(SizeField::Height);
                        let two_locked = crop_tool.binding.locks.locked_count() >= 2;
                        if !two_locked {
                            let eff_ratio = crop_tool
                                .active_ratio_lock()
                                .or_else(|| shift_down.then_some(start_w / start_h));
                            let mut r = compute_crop_resize_rect(
                                handle, start_px, start_rect, cur_px, cw, ch, eff_ratio, state,
                                doc, pt_per_px,
                            );
                            if w_locked {
                                r[0] = start_rect[0];
                                r[2] = start_rect[2];
                            }
                            if h_locked {
                                r[1] = start_rect[1];
                                r[3] = start_rect[3];
                            }
                            crop_tool.rect = Some(r);
                            crop_tool.sync_binding_from_rect();
                        }
                    }
                } else {
                    crop_tool.drag = None;
                }
            }
        }
    }
}

fn paint_crop_overlay(
    stage_painter: &egui::Painter,
    tf: ViewportTransform,
    crop_tool: &CropToolState,
    hover_pos: Option<Pos2>,
    accent: Color32,
) {
    let scrim = Color32::from_rgba_unmultiplied(0, 0, 0, 140);
    let img_rect = tf.image_rect;

    let Some(rect) = crop_tool.rect else {
        // Init Crop mode: entire image dimmed, no crop frame, no handles
        stage_painter.rect_filled(img_rect, 0.0, scrim);
        return;
    };

    let crop_sr = crop_rect_to_screen(tf, rect).intersect(img_rect);
    if !crop_sr.is_positive() {
        stage_painter.rect_filled(img_rect, 0.0, scrim);
        return;
    }

    // 4 dark scrim rectangles outside crop_sr inside img_rect
    if crop_sr.top() > img_rect.top() {
        stage_painter.rect_filled(
            Rect::from_min_max(
                img_rect.left_top(),
                Pos2::new(img_rect.right(), crop_sr.top()),
            ),
            0.0,
            scrim,
        );
    }
    if crop_sr.bottom() < img_rect.bottom() {
        stage_painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(img_rect.left(), crop_sr.bottom()),
                img_rect.right_bottom(),
            ),
            0.0,
            scrim,
        );
    }
    if crop_sr.left() > img_rect.left() {
        stage_painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(img_rect.left(), crop_sr.top()),
                Pos2::new(crop_sr.left(), crop_sr.bottom()),
            ),
            0.0,
            scrim,
        );
    }
    if crop_sr.right() < img_rect.right() {
        stage_painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(crop_sr.right(), crop_sr.top()),
                Pos2::new(img_rect.right(), crop_sr.bottom()),
            ),
            0.0,
            scrim,
        );
    }

    // Rule of Thirds (3×3) thin translucent lines inside crop_sr
    if crop_sr.width() >= 18.0 && crop_sr.height() >= 18.0 {
        let grid_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 95));
        for i in 1..=2 {
            let t = i as f32 / 3.0;
            let x = crop_sr.left() + crop_sr.width() * t;
            let y = crop_sr.top() + crop_sr.height() * t;
            stage_painter.line_segment(
                [Pos2::new(x, crop_sr.top()), Pos2::new(x, crop_sr.bottom())],
                grid_stroke,
            );
            stage_painter.line_segment(
                [Pos2::new(crop_sr.left(), y), Pos2::new(crop_sr.right(), y)],
                grid_stroke,
            );
        }
    }

    // Crisp 1.5 pt white outer border + 1.0 pt dark contrast inner border
    stage_painter.rect_stroke(
        crop_sr,
        0.0,
        Stroke::new(1.5, Color32::WHITE),
        egui::StrokeKind::Outside,
    );
    stage_painter.rect_stroke(
        crop_sr,
        0.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 180)),
        egui::StrokeKind::Inside,
    );

    // 8 handles (4 corners + 4 mid-edges: 8×8 pt crisp white fill with dark stroke / accent on hover)
    let hovered_handle = hover_pos.and_then(|p| hit_test_crop_handle(crop_sr, p));
    let active_handle = match crop_tool.drag {
        Some(CropDragSession::Resize { handle, .. }) => Some(handle),
        _ => None,
    };
    for (handle, hpos) in crop_handle_positions(crop_sr) {
        let is_hot = active_handle == Some(handle) || hovered_handle == Some(handle);
        let hrect = Rect::from_center_size(hpos, Vec2::splat(CROP_HANDLE_SIZE_PT));
        let fill = if is_hot { accent } else { Color32::WHITE };
        let stroke_col = if is_hot {
            Color32::WHITE
        } else {
            Color32::from_rgba_unmultiplied(20, 22, 28, 230)
        };
        stage_painter.rect_filled(hrect, 1.0, fill);
        stage_painter.rect_stroke(
            hrect,
            1.0,
            Stroke::new(1.0, stroke_col),
            egui::StrokeKind::Outside,
        );
    }
}

const fn to_edit_resample(r: EditorResample) -> EditResample {
    match r {
        EditorResample::Nearest => EditResample::Nearest,
        EditorResample::Bilinear => EditResample::Triangle,
        EditorResample::Bicubic => EditResample::CatmullRom,
        EditorResample::Gaussian => EditResample::Gaussian,
        EditorResample::Lanczos => EditResample::Lanczos3,
    }
}

fn paint_four_disjoint_rects(outer: Rect, inner: Rect, mut paint_rect: impl FnMut(Rect)) {
    let inter = outer.intersect(inner);
    if !inter.is_positive() {
        if outer.is_positive() {
            paint_rect(outer);
        }
        return;
    }
    if inter.top() > outer.top() {
        paint_rect(Rect::from_min_max(
            outer.left_top(),
            Pos2::new(outer.right(), inter.top()),
        ));
    }
    if inter.bottom() < outer.bottom() {
        paint_rect(Rect::from_min_max(
            Pos2::new(outer.left(), inter.bottom()),
            outer.right_bottom(),
        ));
    }
    if inter.left() > outer.left() {
        paint_rect(Rect::from_min_max(
            Pos2::new(outer.left(), inter.top()),
            Pos2::new(inter.left(), inter.bottom()),
        ));
    }
    if inter.right() < outer.right() {
        paint_rect(Rect::from_min_max(
            Pos2::new(inter.right(), inter.top()),
            Pos2::new(outer.right(), inter.bottom()),
        ));
    }
}

fn paint_dashed_rect(
    painter: &egui::Painter,
    rect: Rect,
    dash_pt: f32,
    gap_pt: f32,
    stroke: Stroke,
) {
    let tl = rect.left_top();
    let tr = rect.right_top();
    let br = rect.right_bottom();
    let bl = rect.left_bottom();
    paint_dashed_segment(painter, tl, tr, dash_pt, gap_pt, stroke);
    paint_dashed_segment(painter, tr, br, dash_pt, gap_pt, stroke);
    paint_dashed_segment(painter, br, bl, dash_pt, gap_pt, stroke);
    paint_dashed_segment(painter, bl, tl, dash_pt, gap_pt, stroke);
}

fn paint_resize_preview_pill(
    painter: &egui::Painter,
    target_rect: Rect,
    canvas_area: Rect,
    label: &str,
    accent: Color32,
) {
    let galley = painter.layout_no_wrap(
        label.to_owned(),
        FontId::proportional(DesignTokens::TEXT_CAPTION),
        Color32::WHITE,
    );
    let pad = Vec2::new(14.0, 6.0);
    let pill_size = galley.size() + pad;
    let margin = 8.0_f32;
    let mut x = target_rect.center().x - pill_size.x * 0.5;
    let min_x = canvas_area.left() + margin;
    let max_x = (canvas_area.right() - margin - pill_size.x).max(min_x);
    x = x.clamp(min_x, max_x);

    let below_y = target_rect.bottom() + 6.0;
    let inside_y = target_rect.bottom() - pill_size.y - 6.0;
    let raw_y = if below_y + pill_size.y <= canvas_area.bottom() - margin {
        below_y
    } else {
        inside_y
    };
    let min_y = canvas_area.top() + margin;
    let max_y = (canvas_area.bottom() - margin - pill_size.y).max(min_y);
    let y = raw_y.clamp(min_y, max_y);

    let pill_rect = Rect::from_min_size(Pos2::new(x, y), pill_size);
    painter.rect_filled(
        pill_rect,
        4.0,
        Color32::from_rgba_unmultiplied(18, 20, 26, 224),
    );
    painter.rect_stroke(
        pill_rect,
        4.0,
        Stroke::new(1.0, accent),
        egui::StrokeKind::Inside,
    );
    painter.galley(pill_rect.min + pad * 0.5, galley, Color32::WHITE);
}

#[allow(clippy::too_many_arguments)]
fn paint_resize_preview_overlay(
    ctx: &egui::Context,
    stage_painter: &egui::Painter,
    canvas_area: Rect,
    doc: &DocumentSummary,
    doc_store: &SharedDocumentStore,
    pipeline: &mut CanvasPipelineState,
    tf: ViewportTransform,
    preview: &CanvasResizePreview,
    accent: Color32,
) {
    let scrim = Color32::from_rgba_unmultiplied(0, 0, 0, 140);
    match *preview {
        CanvasResizePreview::CanvasSize {
            doc_id,
            new_width,
            new_height,
            anchor,
            background,
            background_visible,
        } => {
            if doc_id != doc.id {
                return;
            }
            let (fx, fy) = anchor.factors();
            let shift_x = ((new_width as i32 - doc.width as i32) as f32 * fx).round();
            let shift_y = ((new_height as i32 - doc.height as i32) as f32 * fy).round();
            let p0 = tf.image_to_screen_pos(Vec2::new(-shift_x, -shift_y));
            let p1 = tf.image_to_screen_pos(Vec2::new(
                -shift_x + new_width as f32,
                -shift_y + new_height as f32,
            ));
            let new_sr = Rect::from_min_max(p0, p1);

            // Expanded regions outside existing canvas
            paint_four_disjoint_rects(new_sr, tf.image_rect, |r| {
                let rc = r.intersect(canvas_area);
                if rc.is_positive() {
                    paint_alpha_checkerboard(stage_painter, rc, 10.0);
                    if background_visible && let Some([cr, cg, cb]) = background {
                        stage_painter.rect_filled(rc, 0.0, Color32::from_rgb(cr, cg, cb));
                    }
                }
            });

            // Clipped-off regions inside existing canvas
            paint_four_disjoint_rects(tf.image_rect, new_sr, |r| {
                let rc = r.intersect(canvas_area);
                if rc.is_positive() {
                    stage_painter.rect_filled(rc, 0.0, scrim);
                }
            });

            if (new_sr.min - tf.image_rect.min).length_sq() > 0.25
                || (new_sr.max - tf.image_rect.max).length_sq() > 0.25
            {
                paint_dashed_rect(
                    stage_painter,
                    tf.image_rect,
                    4.0,
                    4.0,
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 224, 235, 165)),
                );
            }

            stage_painter.rect_stroke(
                new_sr,
                0.0,
                Stroke::new(1.5, accent),
                egui::StrokeKind::Outside,
            );
            stage_painter.rect_stroke(
                new_sr,
                0.0,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 200)),
                egui::StrokeKind::Inside,
            );

            paint_resize_preview_pill(
                stage_painter,
                new_sr,
                canvas_area,
                &format!("{new_width} × {new_height} px"),
                accent,
            );
        }
        CanvasResizePreview::ImageSize {
            doc_id,
            doc_revision,
            new_width,
            new_height,
            resample,
            pad_rgba,
        } => {
            if doc_id != doc.id {
                return;
            }
            let need_src = !matches!(
                pipeline.src_preview_cache.as_ref(),
                Some((cid, crev, _, _, _)) if *cid == doc.id && *crev == doc_revision
            );
            if need_src
                && let Some((sw, sh, _rev, rgba)) =
                    render_document_preview_rgba(doc_store, doc.id, 1024)
            {
                pipeline.src_preview_cache = Some((doc.id, doc_revision, sw, sh, rgba));
            }

            let cache_key = (
                doc.id,
                doc_revision,
                new_width,
                new_height,
                resample,
                pad_rgba,
            );
            if (pipeline.resize_preview_key != Some(cache_key)
                || pipeline.resize_preview_tex.is_none())
                && let Some((_, _, sw, sh, src_rgba)) = pipeline.src_preview_cache.as_ref()
            {
                let max_dim = 1024u32;
                let nw = new_width.max(1);
                let nh = new_height.max(1);
                let max_side = nw.max(nh);
                let (pw, ph) = if max_side <= max_dim {
                    (nw, nh)
                } else {
                    let scale = max_side as f32 / max_dim as f32;
                    (
                        ((nw as f32 / scale).round() as u32).clamp(1, max_dim),
                        ((nh as f32 / scale).round() as u32).clamp(1, max_dim),
                    )
                };
                let (rw, rh) = if pad_rgba.is_some() {
                    let fit_s =
                        (pw as f32 / (*sw).max(1) as f32).min(ph as f32 / (*sh).max(1) as f32);
                    (
                        ((*sw as f32 * fit_s).round() as u32).clamp(1, pw),
                        ((*sh as f32 * fit_s).round() as u32).clamp(1, ph),
                    )
                } else {
                    (pw, ph)
                };
                if let Ok((out_w, out_h, out_rgba)) =
                    resize_rgba8_buffer(src_rgba, *sw, *sh, rw, rh, to_edit_resample(resample))
                    && out_w > 0
                    && out_h > 0
                {
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [out_w as usize, out_h as usize],
                        &out_rgba,
                    );
                    let tex_opts = if resample == EditorResample::Nearest {
                        egui::TextureOptions::NEAREST
                    } else {
                        egui::TextureOptions::LINEAR
                    };
                    let tex = ctx.load_texture(
                        format!("resize_preview_{}_{}", doc.id.0, doc_revision),
                        img,
                        tex_opts,
                    );
                    pipeline.resize_preview_tex = Some(tex);
                    pipeline.resize_preview_key = Some(cache_key);
                }
            }

            let scrim_rect = tf.image_rect.intersect(canvas_area);
            if scrim_rect.is_positive() {
                stage_painter.rect_filled(scrim_rect, 0.0, scrim);
            }

            let avail_w = (canvas_area.width() - 24.0).max(32.0);
            let avail_h = (canvas_area.height() - 24.0).max(32.0);
            let aspect = new_width.max(1) as f32 / new_height.max(1) as f32;
            let old_area = (tf.image_rect.width() * tf.image_rect.height()).max(1.0);
            let mut th = (old_area / aspect).sqrt().max(16.0);
            let mut tw = (th * aspect).max(16.0);
            let clamp_scale = (avail_w / tw).min(avail_h / th).min(1.0);
            tw *= clamp_scale;
            th *= clamp_scale;

            let min_cx = canvas_area.left() + 12.0 + tw * 0.5;
            let max_cx = canvas_area.right() - 12.0 - tw * 0.5;
            let cx = if min_cx <= max_cx {
                tf.image_rect.center().x.clamp(min_cx, max_cx)
            } else {
                canvas_area.center().x
            };
            let min_cy = canvas_area.top() + 12.0 + th * 0.5;
            let max_cy = canvas_area.bottom() - 12.0 - th * 0.5;
            let cy = if min_cy <= max_cy {
                tf.image_rect.center().y.clamp(min_cy, max_cy)
            } else {
                canvas_area.center().y
            };
            let target_rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(tw, th));

            let vis_target = target_rect.intersect(canvas_area);
            if vis_target.is_positive() {
                paint_alpha_checkerboard(stage_painter, vis_target, 10.0);
            }
            if let Some([pr, pg, pb, pa]) = pad_rgba
                && pa > 0
            {
                stage_painter.rect_filled(
                    target_rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(pr, pg, pb, pa),
                );
            }

            let img_rect = if pad_rgba.is_some() {
                let src_aspect = doc.width.max(1) as f32 / doc.height.max(1) as f32;
                let (iw, ih) = if tw / th >= src_aspect {
                    (th * src_aspect, th)
                } else {
                    (tw, tw / src_aspect)
                };
                Rect::from_center_size(target_rect.center(), Vec2::new(iw, ih))
            } else {
                target_rect
            };

            if let Some(tex) = pipeline.resize_preview_tex.as_ref() {
                stage_painter.image(
                    tex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }

            stage_painter.rect_stroke(
                target_rect,
                0.0,
                Stroke::new(1.5, accent),
                egui::StrokeKind::Outside,
            );
            stage_painter.rect_stroke(
                target_rect,
                0.0,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 200)),
                egui::StrokeKind::Inside,
            );

            paint_resize_preview_pill(
                stage_painter,
                target_rect,
                canvas_area,
                &format!("{new_width} × {new_height} px"),
                accent,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_core::{EditorDocument, Layer, new_shared_document_store};

    #[test]
    fn multi_dpi_coordinate_mapping_and_actual_size_preserve_physical_pixels() {
        let canvas = Rect::from_min_size(Pos2::new(40.0, 56.0), Vec2::new(1200.0, 800.0));
        for &ppp in &[1.0_f32, 1.25, 1.5, 2.0] {
            // 100% zoom (1.0) maps 1 document pixel to 1 physical screen pixel
            let tf_100 =
                editor_viewport_transform(canvas, 1920, 1080, 1.0, Vec2::new(12.0, -7.0), ppp);
            assert!(
                (tf_100.effective_scale * ppp - 1.0).abs() < 1e-4,
                "effective_pixel_scale must stay 1.0 at 100% for ppp={ppp}"
            );
            assert!((tf_100.image_rect.width() - (1920.0 / ppp)).abs() < 1e-2);

            for &pt in &[
                Vec2::new(0.0, 0.0),
                Vec2::new(960.0, 540.0),
                Vec2::new(1920.0, 1080.0),
            ] {
                let s = tf_100.image_to_screen_pos(pt);
                let back = tf_100.screen_to_image_px(s);
                assert!((back.x - pt.x).abs() < 1e-3 && (back.y - pt.y).abs() < 1e-3);
            }

            // Fit zoom fits document cleanly inside padded canvas_area
            let fit_z = compute_editor_fit_zoom(canvas, 3840, 2160, ppp);
            let tf_fit = editor_viewport_transform(canvas, 3840, 2160, fit_z, Vec2::ZERO, ppp);
            assert!(tf_fit.image_rect.width() <= canvas.width() - 63.0);
            assert!(tf_fit.image_rect.height() <= canvas.height() - 63.0);
        }
    }

    #[test]
    fn canvas_pipeline_document_switch_and_close_eviction_isolate_caches() {
        let store = new_shared_document_store();
        {
            let mut g = store.write().unwrap();
            for id in [DocumentId(1), DocumentId(2)] {
                let l = Layer::new_empty_raster(LayerId(id.0), "Base".to_owned());
                g.documents.push(EditorDocument::new(
                    id,
                    format!("Doc{}", id.0),
                    None,
                    512,
                    512,
                    vec![l],
                    "New",
                    16,
                    8 * 1024 * 1024,
                ));
            }
        }
        let cfg = EditorConfig::default();
        let mut pipeline = CanvasPipelineState::new(store, &cfg);
        pipeline.last_doc_id = Some(DocumentId(1));
        pipeline.last_structural_gen = (1u64 << 32) ^ 1;
        pipeline
            .gpu_pool
            .ensure_generation(pipeline.last_structural_gen);

        let mut open = HashSet::new();
        open.insert(DocumentId(2));
        pipeline.evict_closed_documents(&open);
        assert!(pipeline.last_doc_id.is_none());
        assert_eq!(pipeline.gpu_pool.cached_count(), 0);
    }

    #[test]
    fn layer_snap_snaps_to_canvas_center_guides_layers_and_grid() {
        use editor_protocol::{BlendMode, Guide, LayerKind, LayerSummary};

        let make_layer = |id: u64, bounds: [i32; 4]| LayerSummary {
            id: LayerId(id),
            name: format!("L{id}"),
            kind: LayerKind::Raster,
            visible: true,
            locked: false,
            alpha_lock: false,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            offset_x: bounds[0],
            offset_y: bounds[1],
            has_mask: false,
            mask_enabled: true,
            mask_linked: true,
            mask_offset_x: 0,
            mask_offset_y: 0,
            mask_thumb_revision: 0,
            clipped_to_below: false,
            pixel_tile_count: 1,
            vector_item_count: 0,
            vector_items: Vec::new(),
            text_preview: None,
            adjustment_label: None,
            bounds_px: Some(bounds),
            properties: None,
            parent_id: None,
            group_expanded: true,
            thumb_revision: 1,
        };

        let doc = DocumentSummary {
            id: DocumentId(1),
            title: "SnapTest".to_owned(),
            path: None,
            save_path: None,
            width: 1000,
            height: 800,
            canvas_background: None,
            canvas_background_visible: true,
            dirty: false,
            active_layer_id: Some(LayerId(1)),
            active_edit_target: LayerEditTarget::Pixels,
            selected_layer_ids: vec![LayerId(1)],
            layers: vec![
                make_layer(1, [0, 0, 100, 100]),
                make_layer(2, [200, 300, 340, 460]),
            ],
            history: Vec::new(),
            history_cursor: 0,
            can_undo: false,
            can_redo: false,
            guides: vec![Guide {
                id: 1,
                orientation: GuideOrientation::Vertical,
                position_px: 700.0,
            }],
            selection: None,
            can_reselect: false,
            saved_selections: Vec::new(),
            doc_revision: 1,
        };

        let mut state = EditorState {
            show_guides: true,
            show_grid: false,
            grid_spacing_px: 64,
            grid_subdivisions: 2,
            snap_enabled: true,
            snap_to_grid: true,
            snap_to_guides: true,
            snap_to_canvas: true,
            snap_to_layers: true,
            snap_tolerance_pt: 8,
            ..Default::default()
        };

        // 1. Center of 100x100 layer near canvas center (500, 400) -> raw offset (447, 353) snaps to (450, 350)
        let (sx, sy, lines) = compute_layer_snap(
            &state,
            &doc,
            LayerId(1),
            0,
            0,
            Some([0, 0, 100, 100]),
            447,
            353,
            1.0,
        );
        assert_eq!((sx, sy), (450, 350));
        assert!(lines.iter().any(|l| l.kind == SnapKind::CanvasCenter));

        // 2. Right edge of 100px layer near Vertical guide at x=700 -> raw offset 596 (right=696) snaps to 600
        let (sx2, _, lines2) = compute_layer_snap(
            &state,
            &doc,
            LayerId(1),
            0,
            0,
            Some([0, 0, 100, 100]),
            596,
            10,
            1.0,
        );
        assert_eq!(sx2, 600);
        assert!(lines2.iter().any(|l| l.kind == SnapKind::Guide));

        // 3. Left edge near Layer 2 left edge (x=200) & top near Layer 2 top (y=300)
        let (sx3, sy3, lines3) = compute_layer_snap(
            &state,
            &doc,
            LayerId(1),
            0,
            0,
            Some([0, 0, 100, 100]),
            204,
            297,
            1.0,
        );
        assert_eq!((sx3, sy3), (200, 300));
        assert!(lines3.iter().any(|l| l.kind == SnapKind::LayerEdge));

        // 4. Grid snap (subdivision step 32 px): raw offset 127 (1px from 128) snaps to 128
        state.show_grid = true;
        let (sx4, _, lines4) = compute_layer_snap(
            &state,
            &doc,
            LayerId(1),
            0,
            0,
            Some([0, 0, 100, 100]),
            127,
            50,
            1.0,
        );
        assert_eq!(sx4, 128);
        assert!(lines4.iter().any(|l| l.kind == SnapKind::Grid));
    }
}
