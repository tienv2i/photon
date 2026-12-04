//! App-local UI components for `photon-image-editor` built directly on `comp-egui-kit`.

pub mod canvas_stage;
pub mod doc_tabs;
pub mod filter_dialogs;
pub mod quick_color;
pub mod right_panels;
pub mod settings_dialog;
pub mod status_bar;
pub mod tool_rail;
pub mod top_bar;
pub mod vector_transform_overlay;

use comp_egui_kit::size_binding::SizeField;
use comp_egui_kit::{SizeBinding, SizeLocks};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{
    AdjustmentSpec, AlignAxis, AlignKind, AlignReference, AutoAdjustmentKind, BlendMode,
    DistributeKind, DocumentId, DocumentSummary, EditorCommand, EditorResample, EditorTool,
    FilterSpec, GradientKind, GradientParams, GradientRepeat, GradientStop, LayerId, LiquifyMode,
    LiquifyStrokeParams, ObjectAlignReference, PathBooleanOp, SelectionMode, TextAlign,
    TextLayerSpec, TransformSpec, TransformTargetKind, VectorPathCommand,
};
use egui::{Pos2, Rect};

pub const TOOLBAR_BTN_SIZE: f32 = 24.0;

pub fn push_semantic(
    semantics: &mut SemanticCollector,
    id: impl Into<String>,
    role: impl Into<String>,
    label: impl Into<String>,
    rect: Rect,
    selected: bool,
) {
    semantics.push_node(id, role, label, Some(rect), true, selected, None);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorMenuKind {
    File,
    Edit,
    Image,
    Layer,
    Path,
    Select,
    Filter,
    Tools,
    View,
    Window,
    Help,
    Appearance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPickerTarget {
    Foreground,
    Background,
    CanvasBackground,
    NewDocBackground,
    GridColor,
    CanvasSizeBackground,
    ImageSizePadBackground,
    GradientStop(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResizeBackgroundChoice {
    #[default]
    KeepCurrent,
    Transparent,
    White,
    Black,
    Custom,
}

#[derive(Debug, Clone)]
pub struct CanvasSizeModalState {
    pub open: bool,
    pub binding: SizeBinding,
    pub anchor: CropAnchor,
    pub bg_choice: ResizeBackgroundChoice,
    pub custom_rgb: [u8; 3],
    pub live_preview: bool,
    pub picker_open: bool,
}

impl Default for CanvasSizeModalState {
    fn default() -> Self {
        Self {
            open: false,
            binding: SizeBinding::new(1, 1),
            anchor: CropAnchor::Center,
            bg_choice: ResizeBackgroundChoice::KeepCurrent,
            custom_rgb: [32, 32, 36],
            live_preview: true,
            picker_open: false,
        }
    }
}

impl CanvasSizeModalState {
    pub fn open_for_doc(&mut self, doc: &DocumentSummary) {
        self.binding = SizeBinding::new(doc.width.max(1), doc.height.max(1));
        self.anchor = CropAnchor::Center;
        self.bg_choice = ResizeBackgroundChoice::KeepCurrent;
        self.live_preview = true;
        self.open = true;
        self.picker_open = false;
        self.custom_rgb = doc.canvas_background.unwrap_or([32, 32, 36]);
    }

    pub fn resolved_background(&self, _current: Option<[u8; 3]>) -> Option<Option<[u8; 3]>> {
        match self.bg_choice {
            ResizeBackgroundChoice::KeepCurrent => None,
            ResizeBackgroundChoice::Transparent => Some(None),
            ResizeBackgroundChoice::White => Some(Some([255, 255, 255])),
            ResizeBackgroundChoice::Black => Some(Some([0, 0, 0])),
            ResizeBackgroundChoice::Custom => Some(Some(self.custom_rgb)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImageSizeModalState {
    pub open: bool,
    pub binding: SizeBinding,
    pub resample: EditorResample,
    pub pad_fill: bool,
    pub pad_choice: ResizeBackgroundChoice,
    pub custom_rgb: [u8; 3],
    pub live_preview: bool,
    pub picker_open: bool,
}

impl Default for ImageSizeModalState {
    fn default() -> Self {
        Self {
            open: false,
            binding: SizeBinding::new(1, 1),
            resample: EditorResample::Bicubic,
            pad_fill: false,
            pad_choice: ResizeBackgroundChoice::Transparent,
            custom_rgb: [0, 0, 0],
            live_preview: true,
            picker_open: false,
        }
    }
}

impl ImageSizeModalState {
    pub fn open_for_doc(&mut self, doc: &DocumentSummary) {
        self.binding = SizeBinding::new(doc.width.max(1), doc.height.max(1));
        self.resample = EditorResample::Bicubic;
        self.pad_fill = false;
        self.pad_choice = ResizeBackgroundChoice::Transparent;
        self.live_preview = true;
        self.open = true;
        self.picker_open = false;
    }

    pub fn effective_pad_rgba(&self) -> Option<[u8; 4]> {
        if !self.pad_fill {
            return None;
        }
        let rgba = match self.pad_choice {
            ResizeBackgroundChoice::KeepCurrent | ResizeBackgroundChoice::Transparent => {
                [0, 0, 0, 0]
            }
            ResizeBackgroundChoice::White => [255, 255, 255, 255],
            ResizeBackgroundChoice::Black => [0, 0, 0, 255],
            ResizeBackgroundChoice::Custom => {
                let [r, g, b] = self.custom_rgb;
                [r, g, b, 255]
            }
        };
        Some(rgba)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasResizePreview {
    CanvasSize {
        doc_id: DocumentId,
        new_width: u32,
        new_height: u32,
        anchor: CropAnchor,
        background: Option<[u8; 3]>,
        background_visible: bool,
    },
    ImageSize {
        doc_id: DocumentId,
        doc_revision: u64,
        new_width: u32,
        new_height: u32,
        resample: EditorResample,
        pad_rgba: Option<[u8; 4]>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaskViewMode {
    Normal,
    Solo,
    Rubylith,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerContextTarget {
    Layer(LayerId),
    Mask(LayerId),
    Background,
}

#[derive(Debug, Clone)]
pub struct PasteOptionsState {
    pub doc_id: DocumentId,
    pub layer_id: LayerId,
    pub layer_name: String,
    pub width: u32,
    pub height: u32,
    pub paste_cursor_offset: Option<[i32; 2]>,
    pub source_label: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct SelectionToolOptions {
    pub mode: SelectionMode,
    pub feather_px: f32,
    pub anti_alias: bool,
    pub wand_tolerance: u8,
    pub wand_contiguous: bool,
    pub sample_all_layers: bool,
    pub magnetic_width_px: u32,
    pub magnetic_contrast_pct: u8,
    pub magnetic_frequency: u8,
}

impl Default for SelectionToolOptions {
    fn default() -> Self {
        Self {
            mode: SelectionMode::Replace,
            feather_px: 0.0,
            anti_alias: true,
            wand_tolerance: 32,
            wand_contiguous: true,
            sample_all_layers: false,
            magnetic_width_px: 10,
            magnetic_contrast_pct: 10,
            magnetic_frequency: 57,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushToolOptions {
    pub size_px: f32,
    pub hardness: f32,
    pub opacity: f32,
    pub flow: f32,
    pub spacing: f32,
}

impl Default for BrushToolOptions {
    fn default() -> Self {
        Self {
            size_px: 24.0,
            hardness: 0.8,
            opacity: 1.0,
            flow: 1.0,
            spacing: 0.15,
        }
    }
}

impl BrushToolOptions {
    pub fn step_size(&mut self, increase: bool) {
        let s = self.size_px;
        let step = if increase {
            if s < 10.0 {
                1.0
            } else if s < 50.0 {
                5.0
            } else if s < 200.0 {
                10.0
            } else if s < 500.0 {
                25.0
            } else {
                50.0
            }
        } else if s <= 10.0 {
            1.0
        } else if s <= 50.0 {
            5.0
        } else if s <= 200.0 {
            10.0
        } else if s <= 500.0 {
            25.0
        } else {
            50.0
        };
        let next = if increase { s + step } else { s - step };
        self.size_px = next.clamp(1.0, 2000.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintToolOptions {
    pub brush: BrushToolOptions,
    pub eraser: BrushToolOptions,
    pub eyedropper_sample_all: bool,
}

impl Default for PaintToolOptions {
    fn default() -> Self {
        Self {
            brush: BrushToolOptions::default(),
            eraser: BrushToolOptions {
                size_px: 32.0,
                ..BrushToolOptions::default()
            },
            eyedropper_sample_all: true,
        }
    }
}

impl PaintToolOptions {
    pub fn active_brush(&self, tool: EditorTool) -> Option<&BrushToolOptions> {
        match tool {
            EditorTool::Brush => Some(&self.brush),
            EditorTool::Eraser => Some(&self.eraser),
            _ => None,
        }
    }

    pub fn active_brush_mut(&mut self, tool: EditorTool) -> Option<&mut BrushToolOptions> {
        match tool {
            EditorTool::Brush => Some(&mut self.brush),
            EditorTool::Eraser => Some(&mut self.eraser),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CropAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    #[default]
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl CropAnchor {
    pub const ALL_ROWS: [[Self; 3]; 3] = [
        [Self::TopLeft, Self::TopCenter, Self::TopRight],
        [Self::MiddleLeft, Self::Center, Self::MiddleRight],
        [Self::BottomLeft, Self::BottomCenter, Self::BottomRight],
    ];

    pub fn factors(self) -> (f32, f32) {
        match self {
            Self::TopLeft => (0.0, 0.0),
            Self::TopCenter => (0.5, 0.0),
            Self::TopRight => (1.0, 0.0),
            Self::MiddleLeft => (0.0, 0.5),
            Self::Center => (0.5, 0.5),
            Self::MiddleRight => (1.0, 0.5),
            Self::BottomLeft => (0.0, 1.0),
            Self::BottomCenter => (0.5, 1.0),
            Self::BottomRight => (1.0, 1.0),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top Left",
            Self::TopCenter => "Top Center",
            Self::TopRight => "Top Right",
            Self::MiddleLeft => "Middle Left",
            Self::Center => "Center",
            Self::MiddleRight => "Middle Right",
            Self::BottomLeft => "Bottom Left",
            Self::BottomCenter => "Bottom Center",
            Self::BottomRight => "Bottom Right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CropHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

#[derive(Debug, Clone, Copy)]
pub enum CropDragSession {
    DrawNew {
        start_screen: Pos2,
        start_px: [i32; 2],
        dragged: bool,
    },
    Move {
        start_px: [i32; 2],
        start_rect: [i32; 4],
    },
    Resize {
        handle: CropHandle,
        start_px: [i32; 2],
        start_rect: [i32; 4],
    },
}

#[derive(Debug, Clone)]
pub struct CropToolState {
    pub initialized_doc: Option<(DocumentId, u64)>,
    pub rect: Option<[i32; 4]>,
    pub binding: SizeBinding,
    pub anchor: CropAnchor,
    pub drag: Option<CropDragSession>,
    /// Set when `ApplyCropRequested` dispatches `CropCanvas` so the cropped document re-enters
    /// with a full-canvas crop box `[0, 0, new_w, new_h]` instead of Init Crop.
    pub post_crop_full: bool,
}

impl Default for CropToolState {
    fn default() -> Self {
        Self {
            initialized_doc: None,
            rect: None,
            binding: SizeBinding::new(1, 1),
            anchor: CropAnchor::Center,
            drag: None,
            post_crop_full: false,
        }
    }
}

impl CropToolState {
    pub fn dims_key(cw: u32, ch: u32) -> u64 {
        ((cw as u64) << 32) | (ch as u64)
    }

    pub fn active_ratio_lock(&self) -> Option<f32> {
        (!self.binding.blank && self.binding.locks.is_locked(SizeField::Ratio))
            .then_some(self.binding.ratio.max(1e-4))
    }

    pub fn reset_to_init(&mut self, doc_id: DocumentId, cw: u32, ch: u32) {
        self.initialized_doc = Some((doc_id, Self::dims_key(cw, ch)));
        self.post_crop_full = false;
        self.rect = None;
        self.binding = SizeBinding::new(cw.max(1), ch.max(1));
        self.binding.set_blank();
        self.drag = None;
    }

    pub fn set_full_canvas_after_crop(&mut self, doc_id: DocumentId, cw: u32, ch: u32) {
        self.initialized_doc = Some((doc_id, Self::dims_key(cw, ch)));
        self.post_crop_full = false;
        self.binding.locks = SizeLocks::default();
        self.set_full_canvas(cw, ch);
        self.drag = None;
    }

    pub fn init_for_document(&mut self, doc: &DocumentSummary) {
        if self.post_crop_full {
            self.set_full_canvas_after_crop(doc.id, doc.width, doc.height);
            return;
        }
        if let Some(sel) = doc.selection {
            let cw = doc.width.max(1) as i32;
            let ch = doc.height.max(1) as i32;
            let x0 = sel.bounds_px[0].clamp(0, cw - 1);
            let y0 = sel.bounds_px[1].clamp(0, ch - 1);
            let x1 = sel.bounds_px[2].clamp(x0 + 1, cw);
            let y1 = sel.bounds_px[3].clamp(y0 + 1, ch);
            if x1 > x0 && y1 > y0 {
                self.initialized_doc = Some((doc.id, Self::dims_key(doc.width, doc.height)));
                self.rect = Some([x0, y0, x1, y1]);
                self.binding = SizeBinding::new((x1 - x0) as u32, (y1 - y0) as u32);
                self.drag = None;
                return;
            }
        }
        self.reset_to_init(doc.id, doc.width, doc.height);
    }

    pub fn set_full_canvas(&mut self, cw: u32, ch: u32) {
        let cw = cw.max(1);
        let ch = ch.max(1);
        self.rect = Some([0, 0, cw as i32, ch as i32]);
        self.binding.set_pixels_preserving_ratio(
            cw,
            ch,
            !self.binding.locks.is_locked(SizeField::Ratio),
        );
    }

    pub fn sync_binding_from_rect(&mut self) {
        if let Some([x0, y0, x1, y1]) = self.rect {
            let w = (x1 - x0).max(1) as u32;
            let h = (y1 - y0).max(1) as u32;
            self.binding.set_pixels_preserving_ratio(
                w,
                h,
                !self.binding.locks.is_locked(SizeField::Ratio),
            );
        }
    }

    pub fn apply_dimensions_with_anchor(&mut self, new_w: u32, new_h: u32, cw: u32, ch: u32) {
        let cw = cw.max(1);
        let ch = ch.max(1);
        let nw = new_w.clamp(1, cw) as i32;
        let nh = new_h.clamp(1, ch) as i32;
        let base = self.rect.unwrap_or([0, 0, cw as i32, ch as i32]);
        let (fx, fy) = self.anchor.factors();
        let ax = base[0] as f32 + (base[2] - base[0]) as f32 * fx;
        let ay = base[1] as f32 + (base[3] - base[1]) as f32 * fy;
        let nx0 = (ax - nw as f32 * fx).round() as i32;
        let ny0 = (ay - nh as f32 * fy).round() as i32;
        let x0 = nx0.clamp(0, cw as i32 - nw);
        let y0 = ny0.clamp(0, ch as i32 - nh);
        self.rect = Some([x0, y0, x0 + nw, y0 + nh]);
        self.binding.set_pixels_preserving_ratio(
            nw as u32,
            nh as u32,
            !self.binding.locks.is_locked(SizeField::Ratio),
        );
    }

    pub fn apply_ratio_preset(&mut self, ratio: Option<f32>, cw: u32, ch: u32) {
        match ratio.filter(|r| r.is_finite() && *r > 0.0) {
            Some(r) => {
                if !self.binding.locks.is_locked(SizeField::Ratio) {
                    if self.binding.locks.locked_count() >= 2 {
                        self.binding.toggle_lock(SizeField::Height);
                    }
                    self.binding.toggle_lock(SizeField::Ratio);
                }
                let cw = cw.max(1);
                let ch = ch.max(1);
                let base = self.rect.unwrap_or([0, 0, cw as i32, ch as i32]);
                let bw = (base[2] - base[0]).max(1) as f32;
                let bh = (base[3] - base[1]).max(1) as f32;
                let (nw, nh) = if bw / bh >= r {
                    let h = bh.round().clamp(1.0, ch as f32) as u32;
                    let w = ((h as f32) * r).round().clamp(1.0, bw.min(cw as f32)) as u32;
                    (w, h)
                } else {
                    let w = bw.round().clamp(1.0, cw as f32) as u32;
                    let h = ((w as f32) / r).round().clamp(1.0, bh.min(ch as f32)) as u32;
                    (w, h)
                };
                self.binding.set_ratio_value(r);
                self.apply_dimensions_with_anchor(nw, nh, cw, ch);
            }
            None => {
                if self.binding.locks.is_locked(SizeField::Ratio) {
                    self.binding.toggle_lock(SizeField::Ratio);
                }
            }
        }
    }

    pub fn nudge(&mut self, dx: i32, dy: i32, cw: u32, ch: u32) {
        if let Some([x0, y0, x1, y1]) = self.rect {
            let w = (x1 - x0).max(1);
            let h = (y1 - y0).max(1);
            let nx0 = (x0 + dx).clamp(0, (cw as i32 - w).max(0));
            let ny0 = (y0 + dy).clamp(0, (ch as i32 - h).max(0));
            self.rect = Some([nx0, ny0, nx0 + w, ny0 + h]);
        }
    }

    /// Sets the active anchor and aligns an existing crop rect to that position within the canvas.
    pub fn set_anchor_and_align(&mut self, anchor: CropAnchor, cw: u32, ch: u32) {
        self.anchor = anchor;
        if let Some([x0, y0, x1, y1]) = self.rect {
            let w = (x1 - x0).clamp(1, cw.max(1) as i32);
            let h = (y1 - y0).clamp(1, ch.max(1) as i32);
            let max_x = (cw as i32 - w).max(0);
            let max_y = (ch as i32 - h).max(0);
            let (fx, fy) = anchor.factors();
            let nx0 = (max_x as f32 * fx).round() as i32;
            let ny0 = (max_y as f32 * fy).round() as i32;
            self.rect = Some([
                nx0.clamp(0, max_x),
                ny0.clamp(0, max_y),
                nx0.clamp(0, max_x) + w,
                ny0.clamp(0, max_y) + h,
            ]);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShapeKind {
    #[default]
    Rect,
    Ellipse,
    Polygon,
    Star,
    Line,
}

impl ShapeKind {
    pub const ALL: [Self; 5] = [
        Self::Rect,
        Self::Ellipse,
        Self::Polygon,
        Self::Star,
        Self::Line,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Rect => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Polygon => "Polygon",
            Self::Star => "Star",
            Self::Line => "Line",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShapeOutputMode {
    #[default]
    Shape,
    Path,
    Pixels,
}

impl ShapeOutputMode {
    pub const ALL: [Self; 3] = [Self::Shape, Self::Path, Self::Pixels];
}

#[derive(Debug, Clone)]
pub struct ShapeToolOptions {
    pub kind: ShapeKind,
    pub output_mode: ShapeOutputMode,
    pub new_layer_per_shape: bool,
    pub fill_enabled: bool,
    pub stroke_enabled: bool,
    pub stroke_width_px: f32,
    pub corner_radius: f32,
    pub polygon_sides: u32,
    pub star_inner_ratio: f32,
    pub arrow_start: bool,
    pub arrow_end: bool,
}

impl Default for ShapeToolOptions {
    fn default() -> Self {
        Self {
            kind: ShapeKind::Rect,
            output_mode: ShapeOutputMode::Shape,
            new_layer_per_shape: false,
            fill_enabled: true,
            stroke_enabled: true,
            stroke_width_px: 3.0,
            corner_radius: 0.0,
            polygon_sides: 6,
            star_inner_ratio: 0.45,
            arrow_start: false,
            arrow_end: false,
        }
    }
}

/// Interactive Bézier anchor point for the Pen Tool (`P`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenAnchor {
    pub pos: [f32; 2],
    pub handle_in: Option<[f32; 2]>,
    pub handle_out: Option<[f32; 2]>,
}

/// Active interactive Pen / Bézier draft path state (zero core mutations until commit).
#[derive(Debug, Clone, Default)]
pub struct PenDraftState {
    pub anchors: Vec<PenAnchor>,
    pub closed: bool,
    pub dragging_handle: bool,
    pub cursor_px: Option<[f32; 2]>,
}

impl PenDraftState {
    pub fn is_active(&self) -> bool {
        !self.anchors.is_empty()
    }

    pub fn clear(&mut self) {
        self.anchors.clear();
        self.closed = false;
        self.dragging_handle = false;
        self.cursor_px = None;
    }

    pub fn to_path_commands(&self) -> Vec<VectorPathCommand> {
        if self.anchors.is_empty() {
            return Vec::new();
        }
        let mut cmds = Vec::with_capacity(self.anchors.len() + 2);
        let first = self.anchors[0];
        cmds.push(VectorPathCommand::MoveTo {
            x: first.pos[0],
            y: first.pos[1],
        });
        for i in 1..self.anchors.len() {
            let prev = self.anchors[i - 1];
            let curr = self.anchors[i];
            if prev.handle_out.is_some() || curr.handle_in.is_some() {
                let c1 = prev.handle_out.unwrap_or(prev.pos);
                let c2 = curr.handle_in.unwrap_or(curr.pos);
                cmds.push(VectorPathCommand::CubicTo {
                    cx1: c1[0],
                    cy1: c1[1],
                    cx2: c2[0],
                    cy2: c2[1],
                    x: curr.pos[0],
                    y: curr.pos[1],
                });
            } else {
                cmds.push(VectorPathCommand::LineTo {
                    x: curr.pos[0],
                    y: curr.pos[1],
                });
            }
        }
        if self.closed && self.anchors.len() >= 2 {
            let last = *self.anchors.last().unwrap();
            if last.handle_out.is_some() || first.handle_in.is_some() {
                let c1 = last.handle_out.unwrap_or(last.pos);
                let c2 = first.handle_in.unwrap_or(first.pos);
                cmds.push(VectorPathCommand::CubicTo {
                    cx1: c1[0],
                    cy1: c1[1],
                    cx2: c2[0],
                    cy2: c2[1],
                    x: first.pos[0],
                    y: first.pos[1],
                });
            }
            cmds.push(VectorPathCommand::Close);
        }
        cmds
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransformMode {
    #[default]
    Free,
    Scale,
    Rotate,
    Skew,
    Distort,
    Perspective,
    Warp,
}

impl TransformMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free Transform",
            Self::Scale => "Scale",
            Self::Rotate => "Rotate",
            Self::Skew => "Skew",
            Self::Distort => "Distort",
            Self::Perspective => "Perspective",
            Self::Warp => "Warp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformHandle {
    Move,
    Rotate,
    Pivot,
    Corner(usize), // 0=TL, 1=TR, 2=BR, 3=BL
    Edge(usize),   // 0=Top, 1=Right, 2=Bottom, 3=Left
    WarpPoint(usize),
}

/// Interactive Transform session state (zero core mutations until `Enter`).
#[derive(Debug, Clone)]
pub struct TransformSession {
    pub doc_id: DocumentId,
    pub target: TransformTargetKind,
    pub mode: TransformMode,
    /// Original source bounding box `[x0, y0, x1, y1]` in canvas pixel coordinates.
    pub src_rect: [f64; 4],
    /// Reference point (pivot) in original source canvas coordinates.
    pub pivot: [f64; 2],
    pub translate: [f64; 2],
    pub scale: [f64; 2],
    pub lock_aspect: bool,
    /// Unified L2 Width / Height / Ratio 2-of-3 binder (shared with Crop panel).
    pub size_binding: comp_egui_kit::size_binding::SizeBinding,
    pub angle_deg: f64,
    pub skew_deg: [f64; 2],
    /// Destination quad `[TL, TR, BR, BL]` used when `use_homography == true` (Distort/Perspective).
    pub dst_quad: [[f64; 2]; 4],
    pub use_homography: bool,
    /// 4×4 row-major Bicubic Bézier control points used when `mode == TransformMode::Warp`.
    pub warp_grid: [[f64; 2]; 16],
    pub warp_preset: String,
    pub warp_bend: f32,
    pub drag_start_warp_grid: [[f64; 2]; 16],
    pub resample: EditorResample,
    pub active_handle: Option<TransformHandle>,
    /// Locked axis during a Perspective corner drag (`Some(true)` = horizontal, `Some(false)` = vertical).
    pub perspective_axis: Option<bool>,
    pub drag_start_px: [f64; 2],
    pub drag_start_translate: [f64; 2],
    pub drag_start_scale: [f64; 2],
    pub drag_start_angle_deg: f64,
    pub drag_start_skew_deg: [f64; 2],
    pub drag_start_quad: [[f64; 2]; 4],
    pub drag_start_pivot: [f64; 2],
    pub drag_start_affine: [f64; 6],
}

impl TransformSession {
    pub fn new(
        doc_id: DocumentId,
        src_rect: [i32; 4],
        mode: TransformMode,
        target: TransformTargetKind,
    ) -> Self {
        let r = [
            f64::from(src_rect[0]),
            f64::from(src_rect[1]),
            f64::from(src_rect[2]),
            f64::from(src_rect[3]),
        ];
        let pivot = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
        let quad = [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]];
        let warp_grid = editor_core::identity_warp_grid(r);
        let src_w = (r[2] - r[0]).abs().round().max(1.0) as u32;
        let src_h = (r[3] - r[1]).abs().round().max(1.0) as u32;
        Self {
            doc_id,
            target,
            mode,
            src_rect: r,
            pivot,
            translate: [0.0, 0.0],
            scale: [1.0, 1.0],
            lock_aspect: false,
            size_binding: comp_egui_kit::size_binding::SizeBinding::new(src_w, src_h),
            angle_deg: 0.0,
            skew_deg: [0.0, 0.0],
            dst_quad: quad,
            use_homography: matches!(mode, TransformMode::Distort | TransformMode::Perspective),
            warp_grid,
            warp_preset: "Custom".to_owned(),
            warp_bend: 0.35,
            drag_start_warp_grid: warp_grid,
            resample: EditorResample::Bicubic,
            active_handle: None,
            perspective_axis: None,
            drag_start_px: [0.0, 0.0],
            drag_start_translate: [0.0, 0.0],
            drag_start_scale: [1.0, 1.0],
            drag_start_angle_deg: 0.0,
            drag_start_skew_deg: [0.0, 0.0],
            drag_start_quad: quad,
            drag_start_pivot: pivot,
            drag_start_affine: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }

    /// Switches transform mode while preserving the in-flight transform geometry.
    pub fn switch_mode(&mut self, next: TransformMode) {
        self.mode = next;
        if matches!(next, TransformMode::Distort | TransformMode::Perspective)
            && !self.use_homography
        {
            self.sync_quad_from_affine();
            self.use_homography = true;
        }
    }

    /// Resets the transform back to identity while preserving target/mode/resample.
    pub fn reset(&mut self) {
        let r = self.src_rect;
        self.pivot = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
        self.translate = [0.0, 0.0];
        self.scale = [1.0, 1.0];
        let src_w = (r[2] - r[0]).abs().round().max(1.0) as u32;
        let src_h = (r[3] - r[1]).abs().round().max(1.0) as u32;
        self.size_binding.reset(src_w, src_h);
        self.angle_deg = 0.0;
        self.skew_deg = [0.0, 0.0];
        self.dst_quad = [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]];
        self.warp_grid = editor_core::identity_warp_grid(r);
        self.warp_preset = "Custom".to_owned();
        self.warp_bend = 0.0;
        self.use_homography = matches!(
            self.mode,
            TransformMode::Distort | TransformMode::Perspective
        );
        self.active_handle = None;
        self.perspective_axis = None;
    }

    /// Moves the displayed pivot to `world_pivot` without shifting the transformed quad.
    pub fn set_world_pivot_preserving_quad(&mut self, world_pivot: [f64; 2]) {
        let m = self.compute_affine_matrix();
        if let Ok(inv) = editor_core::invert_affine_2d(m) {
            let new_src_pivot = editor_core::apply_affine_point(inv, world_pivot);
            self.pivot = new_src_pivot;
            self.translate = [
                world_pivot[0] - new_src_pivot[0],
                world_pivot[1] - new_src_pivot[1],
            ];
        }
    }

    /// Computes the 2D affine matrix `[a, b, c, d, tx, ty]` in canvas coordinates:
    /// `T(pivot + translate) * R(angle) * Skew(skew_x, skew_y) * S(scale_x, scale_y) * T(-pivot)`.
    pub fn compute_affine_matrix(&self) -> [f64; 6] {
        let rad = self.angle_deg.to_radians();
        let cos = rad.cos();
        let sin = rad.sin();
        let kx = self.skew_deg[0].clamp(-80.0, 80.0).to_radians().tan();
        let ky = self.skew_deg[1].clamp(-80.0, 80.0).to_radians().tan();
        let sx = self.scale[0];
        let sy = self.scale[1];

        // M_linear = R * Skew * S
        // Skew * S = [[sx, kx*sy], [ky*sx, sy]]
        let s00 = sx;
        let s01 = kx * sy;
        let s10 = ky * sx;
        let s11 = sy;

        let a = cos * s00 - sin * s10;
        let b = sin * s00 + cos * s10;
        let c = cos * s01 - sin * s11;
        let d = sin * s01 + cos * s11;

        let px = self.pivot[0];
        let py = self.pivot[1];
        let tx = px + self.translate[0] - (a * px + c * py);
        let ty = py + self.translate[1] - (b * px + d * py);
        [a, b, c, d, tx, ty]
    }

    /// Returns the current 4-corner quad `[TL, TR, BR, BL]` in canvas coordinates.
    pub fn current_quad(&self) -> [[f64; 2]; 4] {
        if self.use_homography {
            self.dst_quad
        } else {
            let m = self.compute_affine_matrix();
            let [x0, y0, x1, y1] = self.src_rect;
            let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
            [
                editor_core::apply_affine_point(m, corners[0]),
                editor_core::apply_affine_point(m, corners[1]),
                editor_core::apply_affine_point(m, corners[2]),
                editor_core::apply_affine_point(m, corners[3]),
            ]
        }
    }

    pub fn sync_quad_from_affine(&mut self) {
        let m = self.compute_affine_matrix();
        let [x0, y0, x1, y1] = self.src_rect;
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        self.dst_quad = [
            editor_core::apply_affine_point(m, corners[0]),
            editor_core::apply_affine_point(m, corners[1]),
            editor_core::apply_affine_point(m, corners[2]),
            editor_core::apply_affine_point(m, corners[3]),
        ];
        if self.active_handle.is_some() {
            let src_w = (x1 - x0).abs().max(1.0);
            let src_h = (y1 - y0).abs().max(1.0);
            let cur_w = (src_w * self.scale[0].abs()).round().max(1.0) as u32;
            let cur_h = (src_h * self.scale[1].abs()).round().max(1.0) as u32;
            self.size_binding.set_pixels(cur_w, cur_h);
        }
    }

    pub fn to_transform_spec(&self) -> TransformSpec {
        if self.mode == TransformMode::Warp {
            TransformSpec::MeshWarp {
                src_rect: self.src_rect,
                grid: self.warp_grid,
            }
        } else if self.use_homography {
            TransformSpec::Homography {
                src_rect: self.src_rect,
                dst_quad: self.dst_quad,
            }
        } else {
            TransformSpec::Affine {
                matrix: self.compute_affine_matrix(),
            }
        }
    }
}

/// Options for the Paint Bucket / Flood Fill Tool (`G`).
#[derive(Debug, Clone)]
pub struct FillToolOptions {
    pub tolerance: u8,
    pub opacity: f32,
    pub contiguous: bool,
    pub sample_all_layers: bool,
    pub blend_mode: BlendMode,
}

impl Default for FillToolOptions {
    fn default() -> Self {
        Self {
            tolerance: 24,
            opacity: 1.0,
            contiguous: true,
            sample_all_layers: false,
            blend_mode: BlendMode::Normal,
        }
    }
}

/// Built-in gradient presets ported from Photon legacy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GradientPresetKind {
    #[default]
    FgToBg,
    FgToTransparent,
    Rainbow,
    Sunset,
    Ocean,
    Fire,
    Chrome,
    Vignette,
    Custom,
}

impl GradientPresetKind {
    pub const PRESETS: [Self; 8] = [
        Self::FgToBg,
        Self::FgToTransparent,
        Self::Rainbow,
        Self::Sunset,
        Self::Ocean,
        Self::Fire,
        Self::Chrome,
        Self::Vignette,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::FgToBg => "FG to BG",
            Self::FgToTransparent => "FG to Transparent",
            Self::Rainbow => "Rainbow",
            Self::Sunset => "Sunset",
            Self::Ocean => "Ocean",
            Self::Fire => "Fire",
            Self::Chrome => "Chrome",
            Self::Vignette => "Vignette",
            Self::Custom => "Custom",
        }
    }
}

/// Options for the legacy-inspired multi-stop Gradient Tool (`G`).
#[derive(Debug, Clone)]
pub struct GradientToolOptions {
    pub preset: GradientPresetKind,
    pub stops: Vec<GradientStop>,
    pub selected_stop: usize,
    pub kind: GradientKind,
    pub repeat: GradientRepeat,
    pub blend_mode: BlendMode,
    pub opacity: f32,
    pub reverse: bool,
    pub dither: bool,
}

impl Default for GradientToolOptions {
    fn default() -> Self {
        Self {
            preset: GradientPresetKind::FgToBg,
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: [24, 24, 28],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [255, 255, 255],
                    alpha: 1.0,
                },
            ],
            selected_stop: 0,
            kind: GradientKind::Linear,
            repeat: GradientRepeat::None,
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            reverse: false,
            dither: true,
        }
    }
}

impl GradientToolOptions {
    pub fn effective_stops(&self, fg: [u8; 4], bg: [u8; 4]) -> Vec<GradientStop> {
        match self.preset {
            GradientPresetKind::FgToBg => vec![
                GradientStop {
                    pos: 0.0,
                    color: [fg[0], fg[1], fg[2]],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [bg[0], bg[1], bg[2]],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::FgToTransparent => vec![
                GradientStop {
                    pos: 0.0,
                    color: [fg[0], fg[1], fg[2]],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [fg[0], fg[1], fg[2]],
                    alpha: 0.0,
                },
            ],
            _ => self.stops.clone(),
        }
    }

    pub fn ensure_custom_stops(&mut self, fg: [u8; 4], bg: [u8; 4]) {
        if matches!(
            self.preset,
            GradientPresetKind::FgToBg | GradientPresetKind::FgToTransparent
        ) {
            self.stops = self.effective_stops(fg, bg);
        }
        self.preset = GradientPresetKind::Custom;
        self.selected_stop = self.selected_stop.min(self.stops.len().saturating_sub(1));
    }

    pub fn apply_preset(&mut self, preset: GradientPresetKind, fg: [u8; 4], bg: [u8; 4]) {
        self.preset = preset;
        self.stops = match preset {
            GradientPresetKind::FgToBg => vec![
                GradientStop {
                    pos: 0.0,
                    color: [fg[0], fg[1], fg[2]],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [bg[0], bg[1], bg[2]],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::FgToTransparent => vec![
                GradientStop {
                    pos: 0.0,
                    color: [fg[0], fg[1], fg[2]],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [fg[0], fg[1], fg[2]],
                    alpha: 0.0,
                },
            ],
            GradientPresetKind::Rainbow => vec![
                GradientStop {
                    pos: 0.0,
                    color: [235, 52, 52],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.2,
                    color: [245, 158, 11],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.4,
                    color: [234, 224, 30],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.6,
                    color: [34, 197, 94],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.8,
                    color: [59, 130, 246],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [168, 85, 247],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::Sunset => vec![
                GradientStop {
                    pos: 0.0,
                    color: [30, 27, 75],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.4,
                    color: [190, 24, 93],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.75,
                    color: [249, 115, 22],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [253, 224, 71],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::Ocean => vec![
                GradientStop {
                    pos: 0.0,
                    color: [8, 47, 73],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.5,
                    color: [2, 132, 199],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [125, 211, 252],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::Fire => vec![
                GradientStop {
                    pos: 0.0,
                    color: [24, 8, 8],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.35,
                    color: [185, 28, 28],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.7,
                    color: [245, 158, 11],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [254, 249, 195],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::Chrome => vec![
                GradientStop {
                    pos: 0.0,
                    color: [30, 41, 59],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.45,
                    color: [226, 232, 240],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 0.52,
                    color: [51, 65, 85],
                    alpha: 1.0,
                },
                GradientStop {
                    pos: 1.0,
                    color: [248, 250, 252],
                    alpha: 1.0,
                },
            ],
            GradientPresetKind::Vignette => vec![
                GradientStop {
                    pos: 0.0,
                    color: [0, 0, 0],
                    alpha: 0.0,
                },
                GradientStop {
                    pos: 0.65,
                    color: [0, 0, 0],
                    alpha: 0.15,
                },
                GradientStop {
                    pos: 1.0,
                    color: [0, 0, 0],
                    alpha: 0.9,
                },
            ],
            GradientPresetKind::Custom => self.stops.clone(),
        };
        if preset == GradientPresetKind::Vignette {
            self.kind = GradientKind::Radial;
        }
        self.selected_stop = 0;
    }

    pub fn add_stop_at(&mut self, pos: f64, fg: [u8; 4], bg: [u8; 4]) {
        self.ensure_custom_stops(fg, bg);
        let p = pos.clamp(0.0, 1.0);
        let ramp = editor_core::normalize_gradient_ramp(&self.stops);
        let (rgb, a) = editor_core::sample_gradient_ramp(&ramp, p as f32, false);
        self.stops.push(GradientStop {
            pos: p,
            color: [
                rgb[0].round().clamp(0.0, 255.0) as u8,
                rgb[1].round().clamp(0.0, 255.0) as u8,
                rgb[2].round().clamp(0.0, 255.0) as u8,
            ],
            alpha: f64::from(a.clamp(0.0, 1.0)),
        });
        self.selected_stop = self.stops.len() - 1;
    }

    pub fn remove_selected_stop(&mut self) {
        if self.stops.len() > 2 && self.selected_stop < self.stops.len() {
            self.stops.remove(self.selected_stop);
            self.selected_stop = self.selected_stop.min(self.stops.len() - 1);
            self.preset = GradientPresetKind::Custom;
        }
    }

    pub fn to_params(
        &self,
        start: [f64; 2],
        end: [f64; 2],
        fg: [u8; 4],
        bg: [u8; 4],
    ) -> GradientParams {
        GradientParams {
            start,
            end,
            stops: self.effective_stops(fg, bg),
            kind: self.kind,
            repeat: self.repeat,
            blend_mode: self.blend_mode,
            opacity: self.opacity,
            reverse: self.reverse,
            dither: self.dither,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradientDragHandle {
    Creating,
    Start,
    End,
    Line,
}

/// Interactive on-canvas live Gradient draft (start/end handles + live preview until Enter/Apply).
#[derive(Debug, Clone)]
pub struct GradientDraftState {
    pub doc_id: DocumentId,
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub drag_handle: Option<GradientDragHandle>,
    pub drag_start_px: [f64; 2],
    pub orig_start: [f64; 2],
    pub orig_end: [f64; 2],
}

/// Options for the Liquify Tool (`Shift+X`), ported from Photon legacy.
#[derive(Debug, Clone, Copy)]
pub struct LiquifyToolOptions {
    pub mode: LiquifyMode,
    pub radius_px: f32,
    pub strength: f32,
}

impl Default for LiquifyToolOptions {
    fn default() -> Self {
        Self {
            mode: LiquifyMode::Push,
            radius_px: 40.0,
            strength: 0.5,
        }
    }
}

impl LiquifyToolOptions {
    pub fn to_params(self) -> LiquifyStrokeParams {
        LiquifyStrokeParams {
            mode: self.mode,
            radius_px: self.radius_px,
            strength: self.strength,
        }
    }
}

/// Active on-canvas Liquify drag session (coalesced into 1 Undo step via `gesture_id`).
#[derive(Debug, Clone)]
pub struct LiquifyDragState {
    pub last_px: [f64; 2],
    pub gesture_id: String,
}

/// Options for the interactive Text Tool (`T`).
#[derive(Debug, Clone)]
pub struct TextToolOptions {
    pub text: String,
    pub font_size: f32,
    pub align: TextAlign,
    pub bold: bool,
    pub italic: bool,
    pub line_height: f32,
    pub letter_spacing: f32,
}

impl Default for TextToolOptions {
    fn default() -> Self {
        Self {
            text: "Text".to_owned(),
            font_size: 48.0,
            align: TextAlign::Left,
            bold: false,
            italic: false,
            line_height: 1.25,
            letter_spacing: 0.0,
        }
    }
}

/// Click behavior for the Object Select tool (pointer modifiers can override).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ObjectSelectMode {
    #[default]
    Replace,
    Add,
    Subtract,
}

#[derive(Debug, Clone)]
pub struct ObjectSelectOptions {
    pub mode: ObjectSelectMode,
    pub reference: ObjectAlignReference,
    pub use_fixed_gap: bool,
    pub gap_px: i32,
}

impl Default for ObjectSelectOptions {
    fn default() -> Self {
        Self {
            mode: ObjectSelectMode::Replace,
            reference: ObjectAlignReference::Auto,
            use_fixed_gap: true,
            gap_px: 16,
        }
    }
}

/// Options for Align & Distribute in Move Tool Options.
#[derive(Debug, Clone)]
pub struct AlignToolOptions {
    pub reference: AlignReference,
    pub use_fixed_gap: bool,
    pub gap_px: i32,
}

impl Default for AlignToolOptions {
    fn default() -> Self {
        Self {
            reference: AlignReference::Auto,
            use_fixed_gap: false,
            gap_px: 16,
        }
    }
}

/// What to select after a shape/pen commit resolves to a concrete target layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectCommitSelection {
    VectorItem,
    LayerObject,
    Clear,
}

#[derive(Debug, Clone)]
pub enum EditorUiIntent {
    Command(EditorCommand),
    OpenNewDocModal,
    OpenFillSelectionModal,
    OpenStrokeSelectionModal,
    OpenNewLayerModal,
    OpenCanvasSizeModal,
    OpenImageSizeModal,
    OpenGridOptionsModal,
    OpenNewGuideModal,
    OpenFeatherSelectionModal,
    OpenExpandSelectionModal,
    OpenContractSelectionModal,
    OpenSaveSelectionModal,
    OpenLoadSelectionModal,
    PasteIntoSelectionRequested,
    OpenFileDialog,
    ImportLayerDialog,
    SaveDialog,
    SaveAsDialog,
    ExportDialog,
    RequestCloseDocument {
        doc_id: DocumentId,
    },
    RequestCloseOtherDocuments {
        keep_doc_id: DocumentId,
    },
    RequestCloseDocumentsToRight {
        doc_id: DocumentId,
    },
    RequestCloseAllDocuments,
    StartRenameTab {
        doc_id: DocumentId,
        current_title: String,
    },
    StartRenameFile {
        doc_id: DocumentId,
        current_name: String,
    },
    CopyDocumentPath {
        doc_id: DocumentId,
    },
    DuplicateDocumentRequested {
        doc_id: Option<DocumentId>,
    },
    OpenSettingsDialog,
    ResetPanelLayout,
    SelectAllObjects,
    DeselectObjects,
    SelectAllPathNodes,
    DeselectPathNodes,
    /// Execute a node-level editing operation on the currently selected PathSelect nodes.
    PathNodeOpRequested(editor_protocol::PathNodeOp),
    ObjectSelectionAfterCommit(ObjectCommitSelection),
    ToggleFullscreen,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActualSize,
    CopyLayerRequested,
    CopyMergedRequested,
    CutLayerRequested,
    PasteClipboardRequested {
        at_doc_pos: Option<[i32; 2]>,
    },
    PasteImageDirect {
        width: u32,
        height: u32,
        rgba8: Vec<u8>,
    },
    NewDocumentFromClipboardRequested,
    ExpandCanvasToFitLayer {
        layer_id: LayerId,
    },
    DismissPasteOptions,
    OpenInViewerRequested,
    RevealInManagerRequested,
    OpenColorPicker(ColorPickerTarget),
    ToggleQuickColorPopover {
        target: Option<ColorPickerTarget>,
        anchor: egui::Pos2,
    },
    StartRenameLayer(LayerId, String),
    OpenLayerContextMenu {
        target: LayerContextTarget,
        pos: egui::Pos2,
    },
    ToggleMaskViewMode {
        layer_id: LayerId,
        mode: MaskViewMode,
    },
    LiveStrokeCommitted,
    ApplyCropRequested,
    ResetCropRequested,
    BeginFreeTransform {
        mode: TransformMode,
        target: TransformTargetKind,
    },
    TransformAgainRequested,
    CommitTransformRequested,
    CancelTransformRequested,
    CommitGradientRequested,
    CancelGradientRequested,
    PathBooleanRequested(PathBooleanOp),
    PathObjectToPathRequested,
    PathStrokeToPathRequested,
    PathReverseRequested,
    PathSimplifyRequested,
    PathBlendRequested(u32),
    PathToSelectionRequested,
    PathStrokeWithBrushRequested,
    TogglePluginPanel(String),
    RunPluginPanelAction {
        plugin_id: String,
        action_id: String,
    },
    OpenPluginSettings,
    PenCommitRequested,
    PenMakeSelectionRequested,
    PenStrokePathRequested,
    PenClearRequested,
    OpenAdjustmentDialog(AdjustmentSpec),
    OpenNewAdjustmentLayerDialog(AdjustmentSpec),
    OpenEditAdjustmentLayerDialog(LayerId),
    OpenFilterDialog(FilterSpec),
    RepeatLastFilter,
    ApplyAutoAdjustment(AutoAdjustmentKind),
    ApplyColorAdjustment(AdjustmentSpec),
    ApplyFilter(FilterSpec),
    AddTextLayer {
        name: Option<String>,
        spec: TextLayerSpec,
    },
    UpdateTextLayer {
        layer_id: LayerId,
        spec: TextLayerSpec,
        gesture_id: Option<String>,
    },
    AddAdjustmentLayer {
        name: Option<String>,
        spec: AdjustmentSpec,
    },
    UpdateAdjustmentLayer {
        layer_id: LayerId,
        spec: AdjustmentSpec,
        gesture_id: Option<String>,
    },
    AlignLayers {
        kind: AlignKind,
        reference: AlignReference,
    },
    DistributeLayers {
        kind: DistributeKind,
        reference: AlignReference,
    },
    DistributeLayerSpacing {
        axis: AlignAxis,
        gap_px: Option<i32>,
    },
    SetLayerPosition {
        layer_id: LayerId,
        anchor_x: f32,
        anchor_y: f32,
        x: i32,
        y: i32,
    },
    QuitApp,
    Notice(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_tool_state_anchor_ratio_and_nudge_clamp_inside_canvas() {
        let mut st = CropToolState::default();
        st.reset_to_init(DocumentId(1), 1000, 800);
        assert!(st.rect.is_none());
        assert!(st.active_ratio_lock().is_none());
        assert_eq!(st.binding.locks.locked_count(), 0);
        assert!(st.binding.blank);
        assert_eq!(st.binding.width_text, "0");
        assert_eq!(st.binding.height_text, "0");
        assert_eq!(st.binding.ratio_text, "");

        // Single-click full canvas
        st.set_full_canvas(1000, 800);
        assert_eq!(st.rect, Some([0, 0, 1000, 800]));
        assert_eq!(st.binding.pixel_size(), [1000, 800]);
        assert!(!st.binding.blank);

        // Anchor Center: 500x400 centered in 1000x800 -> [250, 200, 750, 600]
        st.anchor = CropAnchor::Center;
        st.apply_dimensions_with_anchor(500, 400, 1000, 800);
        assert_eq!(st.rect, Some([250, 200, 750, 600]));

        // Anchor BottomRight: shrink to 200x100 keeping (750, 600) fixed -> [550, 500, 750, 600]
        st.anchor = CropAnchor::BottomRight;
        st.apply_dimensions_with_anchor(200, 100, 1000, 800);
        assert_eq!(st.rect, Some([550, 500, 750, 600]));

        // Ratio preset 1:1 from Init mode fits 800x800 inside 1000x800 centered
        st.reset_to_init(DocumentId(1), 1000, 800);
        st.anchor = CropAnchor::Center;
        st.apply_ratio_preset(Some(1.0), 1000, 800);
        assert_eq!(st.rect, Some([100, 0, 900, 800]));
        assert_eq!(st.active_ratio_lock(), Some(1.0));
        assert_eq!(st.binding.ratio_text, "1:1");

        // Post-crop full canvas mode covers the entire new image
        st.set_full_canvas_after_crop(DocumentId(1), 500, 400);
        assert_eq!(st.rect, Some([0, 0, 500, 400]));
        assert!(st.active_ratio_lock().is_none());
        assert_eq!(st.binding.pixel_size(), [500, 400]);

        // Anchor grid click aligns crop rect to corresponding edge/corner/center on canvas
        st.apply_dimensions_with_anchor(200, 100, 1000, 800);
        st.set_anchor_and_align(CropAnchor::TopLeft, 1000, 800);
        assert_eq!(st.rect, Some([0, 0, 200, 100]));
        st.set_anchor_and_align(CropAnchor::BottomRight, 1000, 800);
        assert_eq!(st.rect, Some([800, 700, 1000, 800]));
        st.set_anchor_and_align(CropAnchor::Center, 1000, 800);
        assert_eq!(st.rect, Some([400, 350, 600, 450]));

        // Nudge clamps at canvas edges
        st.reset_to_init(DocumentId(1), 1000, 800);
        st.apply_dimensions_with_anchor(800, 800, 1000, 800);
        st.nudge(500, -50, 1000, 800);
        assert_eq!(st.rect, Some([200, 0, 1000, 800]));
    }

    #[test]
    fn canvas_and_image_size_modal_states_resolve_defaults_and_backgrounds() {
        let doc = DocumentSummary {
            id: DocumentId(7),
            title: "Test".to_owned(),
            path: None,
            save_path: None,
            width: 1200,
            height: 800,
            canvas_background: Some([10, 20, 30]),
            canvas_background_visible: true,
            dirty: false,
            active_layer_id: None,
            active_edit_target: editor_protocol::LayerEditTarget::Pixels,
            selected_layer_ids: Vec::new(),
            layers: Vec::new(),
            history: Vec::new(),
            history_cursor: 0,
            can_undo: false,
            can_redo: false,
            guides: Vec::new(),
            doc_revision: 3,
            selection: None,
            can_reselect: false,
            saved_selections: Vec::new(),
        };

        let mut cs = CanvasSizeModalState::default();
        cs.open_for_doc(&doc);
        assert!(cs.open);
        assert!(cs.live_preview);
        assert!(!cs.picker_open);
        assert_eq!(cs.binding.pixel_size(), [1200, 800]);
        assert_eq!(cs.anchor, CropAnchor::Center);
        assert_eq!(cs.bg_choice, ResizeBackgroundChoice::KeepCurrent);
        assert_eq!(cs.custom_rgb, [10, 20, 30]);
        assert_eq!(cs.resolved_background(doc.canvas_background), None);
        cs.bg_choice = ResizeBackgroundChoice::Transparent;
        assert_eq!(cs.resolved_background(doc.canvas_background), Some(None));
        cs.bg_choice = ResizeBackgroundChoice::White;
        assert_eq!(
            cs.resolved_background(doc.canvas_background),
            Some(Some([255, 255, 255]))
        );
        cs.bg_choice = ResizeBackgroundChoice::Black;
        assert_eq!(
            cs.resolved_background(doc.canvas_background),
            Some(Some([0, 0, 0]))
        );
        cs.bg_choice = ResizeBackgroundChoice::Custom;
        cs.custom_rgb = [44, 55, 66];
        assert_eq!(
            cs.resolved_background(doc.canvas_background),
            Some(Some([44, 55, 66]))
        );

        let mut is = ImageSizeModalState::default();
        is.open_for_doc(&doc);
        assert!(is.open);
        assert!(is.live_preview);
        assert!(!is.picker_open);
        assert_eq!(is.binding.pixel_size(), [1200, 800]);
        assert_eq!(is.resample, EditorResample::Bicubic);
        assert!(!is.pad_fill);
        assert_eq!(is.effective_pad_rgba(), None);
        is.pad_fill = true;
        is.pad_choice = ResizeBackgroundChoice::Transparent;
        assert_eq!(is.effective_pad_rgba(), Some([0, 0, 0, 0]));
        is.pad_choice = ResizeBackgroundChoice::White;
        assert_eq!(is.effective_pad_rgba(), Some([255, 255, 255, 255]));
        is.pad_choice = ResizeBackgroundChoice::Black;
        assert_eq!(is.effective_pad_rgba(), Some([0, 0, 0, 255]));
        is.pad_choice = ResizeBackgroundChoice::Custom;
        is.custom_rgb = [12, 34, 56];
        assert_eq!(is.effective_pad_rgba(), Some([12, 34, 56, 255]));
    }

    #[test]
    fn transform_session_pivot_move_preserves_quad_and_mode_switch_preserves_state() {
        let mut sess = TransformSession::new(
            DocumentId(1),
            [100, 50, 300, 150],
            TransformMode::Scale,
            TransformTargetKind::ActiveLayerOrSelection,
        );
        sess.scale = [1.5, 0.75];
        sess.angle_deg = 32.0;
        sess.translate = [20.0, -10.0];
        let quad_before = sess.current_quad();

        // Repositioning the pivot in world space must not jump the quad by even 1e-6 px.
        sess.set_world_pivot_preserving_quad([240.0, 120.0]);
        let quad_after = sess.current_quad();
        for i in 0..4 {
            assert!((quad_before[i][0] - quad_after[i][0]).abs() < 1e-6);
            assert!((quad_before[i][1] - quad_after[i][1]).abs() < 1e-6);
        }

        // Switching to Distort preserves the transformed quad as homography.
        sess.switch_mode(TransformMode::Distort);
        assert!(sess.use_homography);
        let quad_distort = sess.current_quad();
        for i in 0..4 {
            assert!((quad_before[i][0] - quad_distort[i][0]).abs() < 1e-6);
            assert!((quad_before[i][1] - quad_distort[i][1]).abs() < 1e-6);
        }

        // Reset restores identity quad while preserving Distort mode.
        sess.reset();
        assert_eq!(sess.mode, TransformMode::Distort);
        assert!(sess.use_homography);
        assert_eq!(
            sess.current_quad(),
            [[100.0, 50.0], [300.0, 50.0], [300.0, 150.0], [100.0, 150.0]]
        );
    }
}
