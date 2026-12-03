//! Typed domain protocol (commands, queries, events, per-app config, and state DTOs)
//! for `photon-image-editor`.
//!
//! Zero runtime, image decoder, or GUI dependencies.

pub mod config;

use std::path::Path;

use fw_protocol::{ProtocolCommand, ProtocolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use config::{
    AppearanceConfig, CanvasBackgroundMode, ConfigAntiAliasingMode, ConfigFontChoice,
    ConfigThemeMode, EDITOR_CONFIG_VERSION, EditorCompanionAppsConfig, EditorConfig,
    EditorPerformanceConfig, EditorQuickActionConfig, EditorQuickActionId, EditorWorkspaceConfig,
    GridStyle, StartupWindowMode,
};

pub const EDITOR_APP_SLUG: &str = "photon-image-editor";
pub const EDITOR_APP_ID_BASE: &str = "io.github.tienv2i.Photon.ImageEditor";
pub const EDITOR_DISPLAY_NAME: &str = "Photon Editor";
pub const EDITOR_ENV_PREFIX: &str = "PHOTON_EDITOR";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct DocumentId(pub u64);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct LayerId(pub u64);

/// Resampling kernel for `ResizeImage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditorResample {
    Nearest,
    Bilinear,
    #[default]
    Bicubic,
    Gaussian,
    Lanczos,
}

impl EditorResample {
    pub const ALL: [Self; 5] = [
        Self::Nearest,
        Self::Bilinear,
        Self::Bicubic,
        Self::Gaussian,
        Self::Lanczos,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Nearest => "Nearest",
            Self::Bilinear => "Bilinear",
            Self::Bicubic => "Bicubic",
            Self::Gaussian => "Gaussian",
            Self::Lanczos => "Lanczos",
        }
    }
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}

impl BlendMode {
    pub const ALL: [Self; 7] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::Difference,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Overlay => "Overlay",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::Difference => "Difference",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    #[default]
    Raster,
    Vector,
    Text,
    Group,
    Adjustment,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditorTool {
    #[default]
    Move,
    Hand,
    Zoom,
    SelectRect,
    SelectEllipse,
    SelectLasso,
    SelectPolyLasso,
    SelectMagneticLasso,
    SelectMagicWand,
    Crop,
    Brush,
    Eraser,
    Gradient,
    Eyedropper,
    Text,
    Shape,
}

impl EditorTool {
    pub const fn is_implemented_phase9(self) -> bool {
        matches!(
            self,
            Self::Move
                | Self::Hand
                | Self::Zoom
                | Self::SelectRect
                | Self::SelectEllipse
                | Self::SelectLasso
                | Self::SelectPolyLasso
                | Self::SelectMagneticLasso
                | Self::SelectMagicWand
                | Self::Crop
                | Self::Brush
                | Self::Eraser
                | Self::Eyedropper
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Move => "Move (V)",
            Self::Hand => "Hand / Pan (H)",
            Self::Zoom => "Zoom (Z)",
            Self::SelectRect => "Rectangular Marquee (M)",
            Self::SelectEllipse => "Elliptical Marquee (M)",
            Self::SelectLasso => "Lasso (L)",
            Self::SelectPolyLasso => "Polygonal Lasso (L)",
            Self::SelectMagneticLasso => "Magnetic Lasso (L)",
            Self::SelectMagicWand => "Magic Wand (W)",
            Self::Crop => "Crop (C)",
            Self::Brush => "Brush (B)",
            Self::Eraser => "Eraser (E)",
            Self::Gradient => "Gradient (G) — Post-Phase 9",
            Self::Eyedropper => "Eyedropper (I)",
            Self::Text => "Text (T) — Post-Phase 9",
            Self::Shape => "Shape (U) — Post-Phase 9",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::Hand => "Hand",
            Self::Zoom => "Zoom",
            Self::SelectRect => "Marquee",
            Self::SelectEllipse => "Ellipse",
            Self::SelectLasso => "Lasso",
            Self::SelectPolyLasso => "Poly Lasso",
            Self::SelectMagneticLasso => "Magnetic Lasso",
            Self::SelectMagicWand => "Magic Wand",
            Self::Crop => "Crop",
            Self::Brush => "Brush",
            Self::Eraser => "Eraser",
            Self::Gradient => "Gradient",
            Self::Eyedropper => "Eyedropper",
            Self::Text => "Text",
            Self::Shape => "Shape",
        }
    }
}

/// Brush tool kind for [`BrushStrokeParams`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BrushKind {
    #[default]
    Brush,
    Eraser,
}

/// Parameters for a deterministic Brush or Eraser stroke.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrushStrokeParams {
    #[serde(default)]
    pub kind: BrushKind,
    pub size_px: f32,
    pub hardness: f32,
    pub opacity: f32,
    pub flow: f32,
    pub spacing: f32,
    pub rgba: [u8; 4],
}

impl Default for BrushStrokeParams {
    fn default() -> Self {
        Self {
            kind: BrushKind::Brush,
            size_px: 24.0,
            hardness: 0.8,
            opacity: 1.0,
            flow: 1.0,
            spacing: 0.15,
            rgba: [255, 255, 255, 255],
        }
    }
}

/// Boolean combine mode when a new selection shape is applied to an existing selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// Lightweight (pixel-free) summary of the active document selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SelectionSummary {
    /// Tight non-zero bounds `[x0, y0, x1_excl, y1_excl]` in canvas pixels.
    pub bounds_px: [i32; 4],
    /// Bumped on every selection change (also on Undo/Redo); use as contour cache key.
    pub revision: u64,
    /// `true` when the selection is exactly a hard-edged rectangle.
    pub is_rect: bool,
}

/// Lightweight (pixel-free) summary of a named selection saved on a document (channel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SavedSelectionSummary {
    pub id: u64,
    pub name: String,
    pub bounds_px: [i32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuideOrientation {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Guide {
    pub id: u64,
    pub orientation: GuideOrientation,
    pub position_px: f32,
}

/// Mode used when creating a new layer mask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerMaskMode {
    #[default]
    RevealAll,
    HideAll,
    RevealSelection,
    HideSelection,
}

/// Active edit target on the active layer (RGB+A pixels vs. layer mask).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerEditTarget {
    #[default]
    Pixels,
    Mask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LayerSummary {
    pub id: LayerId,
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub locked: bool,
    pub alpha_lock: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    pub offset_x: i32,
    pub offset_y: i32,
    pub has_mask: bool,
    pub mask_enabled: bool,
    #[serde(default = "default_true")]
    pub mask_linked: bool,
    #[serde(default)]
    pub mask_offset_x: i32,
    #[serde(default)]
    pub mask_offset_y: i32,
    #[serde(default)]
    pub mask_thumb_revision: u64,
    pub clipped_to_below: bool,
    pub pixel_tile_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_px: Option<[i32; 4]>,
    pub thumb_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HistoryEntrySummary {
    pub index: usize,
    pub label: String,
    pub approx_bytes: usize,
    pub is_current: bool,
}

fn default_true() -> bool {
    true
}

fn default_one() -> f32 {
    1.0
}

fn default_grid_subdivisions() -> u8 {
    4
}

fn default_grid_color_rgb() -> [u8; 3] {
    [120, 160, 220]
}

fn default_grid_opacity_pct() -> u8 {
    35
}

fn default_snap_tolerance_pt() -> u8 {
    8
}

fn default_magic_wand_tolerance() -> u8 {
    32
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DocumentSummary {
    pub id: DocumentId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_path: Option<String>,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_background: Option<[u8; 3]>,
    #[serde(default = "default_true")]
    pub canvas_background_visible: bool,
    pub dirty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_layer_id: Option<LayerId>,
    #[serde(default)]
    pub active_edit_target: LayerEditTarget,
    pub selected_layer_ids: Vec<LayerId>,
    pub layers: Vec<LayerSummary>,
    pub history: Vec<HistoryEntrySummary>,
    pub history_cursor: usize,
    pub can_undo: bool,
    pub can_redo: bool,
    pub guides: Vec<Guide>,
    pub doc_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<SelectionSummary>,
    #[serde(default)]
    pub can_reselect: bool,
    #[serde(default)]
    pub saved_selections: Vec<SavedSelectionSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EditorDiagnostics {
    pub allocated_layer_tiles: usize,
    pub unique_layer_tiles: usize,
    pub layer_tile_bytes: u64,
    pub cpu_cache_tiles: usize,
    pub cpu_cache_bytes: u64,
    pub gpu_tile_count: usize,
    pub gpu_tile_bytes: u64,
    pub undo_entries: usize,
    pub undo_bytes: u64,
    pub dirty_tile_count: usize,
    pub last_composite_ms: f64,
    pub gpu_cache_hits: u64,
    pub gpu_cache_misses: u64,
    pub cancelled_jobs: u64,
    #[serde(default)]
    pub composite_tiles_computed: u64,
    #[serde(default)]
    pub cpu_cache_hits: u64,
    #[serde(default)]
    pub cpu_cache_misses: u64,
    #[serde(default)]
    pub gpu_uploads: u64,
    #[serde(default)]
    pub gpu_uploaded_bytes: u64,
    #[serde(default)]
    pub pending_jobs: usize,
    #[serde(default)]
    pub frame_time_ms_p50: f32,
    #[serde(default)]
    pub frame_time_ms_p95: f32,
    #[serde(default)]
    pub frame_time_ms_p99: f32,
    #[serde(default)]
    pub gpu_uploads_last_frame: u64,
    #[serde(default)]
    pub idle_gpu_uploads: u64,
    #[serde(default)]
    pub pan: [f32; 2],
    #[serde(default)]
    pub zoom: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EditorState {
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_doc_id: Option<DocumentId>,
    pub documents: Vec<DocumentSummary>,
    pub active_tool: EditorTool,
    pub fg_color: [u8; 4],
    pub bg_color: [u8; 4],
    pub show_rulers: bool,
    pub show_guides: bool,
    #[serde(default)]
    pub guides_locked: bool,
    pub show_grid: bool,
    pub grid_spacing_px: u32,
    #[serde(default = "default_grid_subdivisions")]
    pub grid_subdivisions: u8,
    #[serde(default)]
    pub grid_style: GridStyle,
    #[serde(default = "default_grid_color_rgb")]
    pub grid_color: [u8; 3],
    #[serde(default = "default_grid_opacity_pct")]
    pub grid_opacity_pct: u8,
    #[serde(default = "default_true")]
    pub snap_enabled: bool,
    #[serde(default = "default_true")]
    pub snap_to_grid: bool,
    #[serde(default = "default_true")]
    pub snap_to_guides: bool,
    #[serde(default = "default_true")]
    pub snap_to_canvas: bool,
    #[serde(default = "default_true")]
    pub snap_to_layers: bool,
    #[serde(default = "default_snap_tolerance_pt")]
    pub snap_tolerance_pt: u8,
    #[serde(default = "default_true")]
    pub show_selection_edges: bool,
    #[serde(default)]
    pub quick_mask_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<ProtocolError>,
    #[serde(default)]
    pub focus_request_seq: u64,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            revision: 0,
            active_doc_id: None,
            documents: Vec::new(),
            active_tool: EditorTool::Move,
            fg_color: [255, 255, 255, 255],
            bg_color: [0, 0, 0, 255],
            show_rulers: true,
            show_guides: true,
            guides_locked: false,
            show_grid: false,
            grid_spacing_px: 32,
            grid_subdivisions: default_grid_subdivisions(),
            grid_style: GridStyle::Lines,
            grid_color: default_grid_color_rgb(),
            grid_opacity_pct: default_grid_opacity_pct(),
            snap_enabled: true,
            snap_to_grid: true,
            snap_to_guides: true,
            snap_to_canvas: true,
            snap_to_layers: true,
            snap_tolerance_pt: default_snap_tolerance_pt(),
            show_selection_edges: true,
            quick_mask_mode: false,
            last_error: None,
            focus_request_seq: 0,
        }
    }
}

impl EditorState {
    pub fn active_document(&self) -> Option<&DocumentSummary> {
        let id = self.active_doc_id?;
        self.documents.iter().find(|d| d.id == id)
    }

    pub fn normalized(&self) -> Self {
        let mut copy = self.clone();
        copy.revision = 0;
        copy.focus_request_seq = 0;
        for doc in &mut copy.documents {
            doc.doc_revision = 0;
            doc.path = doc.path.as_deref().map(normalize_path_str);
            doc.save_path = doc.save_path.as_deref().map(normalize_path_str);
            for l in &mut doc.layers {
                l.thumb_revision = 0;
                l.mask_thumb_revision = 0;
            }
        }
        copy
    }
}

fn normalize_path_str(raw: &str) -> String {
    Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| format!("<path>/{s}"))
        .unwrap_or_else(|| "<path>".to_owned())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditorCommand {
    NewDocument {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        width: u32,
        height: u32,
    },
    /// Duplicates an open document (or the active document if `doc_id` is `None`) using CoW
    /// tile sharing (0 new pixel bytes allocated until edited).
    DuplicateDocument {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        doc_id: Option<DocumentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    CloseDocument {
        doc_id: DocumentId,
    },
    SelectDocument {
        doc_id: DocumentId,
    },
    /// Renames an open document tab title (in-memory metadata, does not rename any file on disk).
    RenameDocument {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        doc_id: Option<DocumentId>,
        title: String,
    },
    /// Renames the on-disk file associated with an open document in its current directory
    /// and updates `path`, `save_path`, and `title`.
    RenameDocumentFile {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        doc_id: Option<DocumentId>,
        new_file_name: String,
    },
    OpenFile {
        path: String,
    },
    ImportLayer {
        path: String,
    },
    PasteClipboardLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        offset_x: i32,
        offset_y: i32,
        center_in_canvas: bool,
    },
    /// Pastes clipboard pixels as a new raster layer centered in the active selection,
    /// attaches the active selection as that layer's mask, and clears the selection
    /// (single atomic Undo step).
    PasteIntoSelection {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    SaveDocument {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    ExportDocument {
        path: String,
        #[serde(default)]
        confirm_flatten: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quality: Option<u8>,
    },
    SetActiveTool {
        tool: EditorTool,
    },
    SetForegroundColor {
        rgba: [u8; 4],
    },
    SetBackgroundColor {
        rgba: [u8; 4],
    },
    SwapColors,
    ResetColors,
    ToggleRulers,
    ToggleGuides,
    ToggleLockGuides,
    ToggleGrid,
    SetGridSpacing {
        spacing_px: u32,
    },
    SetGridOptions {
        spacing_px: u32,
        subdivisions: u8,
        style: GridStyle,
        color: [u8; 3],
        opacity_pct: u8,
    },
    ToggleSnap,
    SetSnapOptions {
        enabled: bool,
        to_grid: bool,
        to_guides: bool,
        to_canvas: bool,
        to_layers: bool,
        tolerance_pt: u8,
    },
    AddGuide {
        orientation: GuideOrientation,
        position_px: f32,
    },
    MoveGuide {
        guide_id: u64,
        position_px: f32,
    },
    RemoveGuide {
        guide_id: u64,
    },
    ClearGuides,
    AddEmptyLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    AddLayerWithOptions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default)]
        blend_mode: BlendMode,
        #[serde(default = "default_one")]
        opacity: f32,
        #[serde(default)]
        clipped_to_below: bool,
    },
    DeleteLayer {
        layer_id: LayerId,
    },
    DuplicateLayer {
        layer_id: LayerId,
    },
    RenameLayer {
        layer_id: LayerId,
        name: String,
    },
    ReorderLayer {
        layer_id: LayerId,
        new_index: usize,
    },
    SelectLayers {
        layer_ids: Vec<LayerId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_layer_id: Option<LayerId>,
    },
    SetLayerVisibility {
        layer_id: LayerId,
        visible: bool,
    },
    SetLayerLocked {
        layer_id: LayerId,
        locked: bool,
    },
    SetLayerAlphaLock {
        layer_id: LayerId,
        alpha_lock: bool,
    },
    SetLayerOpacity {
        layer_id: LayerId,
        opacity: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    SetLayerBlendMode {
        layer_id: LayerId,
        blend_mode: BlendMode,
    },
    MoveLayer {
        layer_id: LayerId,
        offset_x: i32,
        offset_y: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    AddLayerMask {
        layer_id: LayerId,
        #[serde(default)]
        mode: LayerMaskMode,
    },
    RemoveLayerMask {
        layer_id: LayerId,
    },
    ApplyLayerMask {
        layer_id: LayerId,
    },
    InvertLayerMask {
        layer_id: LayerId,
    },
    SetLayerMaskEnabled {
        layer_id: LayerId,
        enabled: bool,
    },
    SetLayerMaskLinked {
        layer_id: LayerId,
        linked: bool,
    },
    MoveLayerMask {
        layer_id: LayerId,
        offset_x: i32,
        offset_y: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    SetLayerEditTarget {
        layer_id: LayerId,
        target: LayerEditTarget,
    },
    LoadSelectionFromMask {
        layer_id: LayerId,
        #[serde(default)]
        mode: SelectionMode,
    },
    TransferLayerMask {
        from_layer_id: LayerId,
        to_layer_id: LayerId,
        #[serde(default)]
        copy: bool,
    },
    SoloLayerVisibility {
        layer_id: LayerId,
    },
    SetLayerClipped {
        layer_id: LayerId,
        clipped: bool,
    },
    /// Sets the pinned bottom canvas background fill (`None` = transparent, `Some([r, g, b])` = solid)
    /// and its visibility toggle (`0` tile RAM).
    SetCanvasBackground {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<[u8; 3]>,
        #[serde(default = "default_true")]
        visible: bool,
    },
    /// Resizes the document canvas dimensions, optionally anchoring existing content
    /// (`anchor_x`, `anchor_y` in `0.0..=1.0`, default `0.0`) and setting canvas background
    /// (`None` = keep existing, `Some(None)` = transparent, `Some(Some(rgb))` = solid).
    ResizeCanvas {
        width: u32,
        height: u32,
        #[serde(default)]
        anchor_x: f32,
        #[serde(default)]
        anchor_y: f32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_double_option"
        )]
        background: Option<Option<[u8; 3]>>,
    },
    /// Resamples the entire document (all raster layers, masks, guides, and selection)
    /// to `width × height` using `resample` (exact when `pad_rgba` is `None`, or
    /// aspect-preserving fit centered with `pad_rgba` margin fill when `Some`).
    ResizeImage {
        width: u32,
        height: u32,
        #[serde(default)]
        resample: EditorResample,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pad_rgba: Option<[u8; 4]>,
    },
    /// Scales a raster layer proportionally to fit within the document canvas and centers it.
    FitLayerToCanvas {
        layer_id: LayerId,
    },
    /// Selects the whole canvas (`0` tiles allocated).
    SelectAll,
    Deselect,
    /// Restores the most recently deselected / replaced selection.
    Reselect,
    InvertSelection,
    ToggleSelectionEdges,
    ToggleQuickMask,
    /// Rectangular marquee in canvas pixel coordinates `[x0, y0, x1, y1]`.
    SelectRect {
        rect: [i32; 4],
        #[serde(default)]
        mode: SelectionMode,
        #[serde(default)]
        feather_px: f32,
    },
    /// Elliptical marquee inscribed in `rect` (canvas pixel coordinates).
    SelectEllipse {
        rect: [i32; 4],
        #[serde(default)]
        mode: SelectionMode,
        #[serde(default)]
        feather_px: f32,
        #[serde(default = "default_true")]
        anti_alias: bool,
    },
    /// Polygonal / freehand / magnetic lasso closed polygon in canvas pixel coordinates.
    SelectPolygon {
        points: Vec<[f32; 2]>,
        #[serde(default)]
        mode: SelectionMode,
        #[serde(default)]
        feather_px: f32,
        #[serde(default = "default_true")]
        anti_alias: bool,
    },
    /// Magic Wand color-tolerance selection starting at `seed_px` (canvas pixel coordinates).
    SelectMagicWand {
        seed_px: [i32; 2],
        #[serde(default = "default_magic_wand_tolerance")]
        tolerance: u8,
        #[serde(default = "default_true")]
        contiguous: bool,
        #[serde(default)]
        sample_all_layers: bool,
        #[serde(default = "default_true")]
        anti_alias: bool,
        #[serde(default)]
        mode: SelectionMode,
        #[serde(default)]
        feather_px: f32,
    },
    /// Expands the active selection outward by `radius_px` pixels (morphological dilation).
    ExpandSelection {
        radius_px: u32,
    },
    /// Contracts the active selection inward by `radius_px` pixels (morphological erosion).
    ContractSelection {
        radius_px: u32,
    },
    /// Moves the selection outline (not the pixels) by `(dx, dy)` canvas pixels.
    OffsetSelection {
        dx: i32,
        dy: i32,
    },
    /// Moves pixels inside the active selection on the active raster layer by `(dx, dy)` canvas
    /// pixels and shifts the selection outline along with them. Consecutive calls sharing the
    /// same `gesture_id` coalesce into one Undo step without trails or double resampling.
    MoveSelectedPixels {
        dx: i32,
        dy: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Builds a selection from the layer's alpha channel (Ctrl+Click layer thumbnail).
    LoadSelectionFromLayer {
        layer_id: LayerId,
        #[serde(default)]
        mode: SelectionMode,
    },
    /// Saves the active selection onto the document under a name (or combines into `overwrite_id`).
    SaveSelection {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overwrite_id: Option<u64>,
        #[serde(default)]
        mode: SelectionMode,
    },
    /// Loads a saved selection into the active selection with boolean combine and optional invert.
    LoadSavedSelection {
        id: u64,
        #[serde(default)]
        mode: SelectionMode,
        #[serde(default)]
        invert: bool,
    },
    /// Deletes a saved selection channel from the document.
    DeleteSavedSelection {
        id: u64,
    },
    FeatherSelection {
        radius_px: f32,
    },
    /// Clears pixels inside the selection on the active layer (blocked if locked / hidden).
    ClearSelectionPixels,
    /// Fills the selection on the active layer with a straight RGBA color (source-over).
    FillSelection {
        rgba: [u8; 4],
    },
    /// Copies the selected pixels of the active layer into a new layer (duplicates layer if no selection).
    LayerViaCopy,
    /// Moves the selected pixels of the active layer into a new layer.
    LayerViaCut,
    /// Crops the canvas to the selection bounds (single atomic Undo step).
    CropToSelection,
    /// Crops the canvas to `rect` (`[x0, y0, x1_excl, y1_excl]` in canvas pixels, single atomic Undo step).
    CropCanvas {
        rect: [i32; 4],
    },
    /// Converts the current selection into a layer mask on `layer_id`.
    AddMaskFromSelection {
        layer_id: LayerId,
    },
    /// Applies a Brush or Eraser stroke along canvas-space polyline `points`.
    ApplyBrushStroke {
        params: BrushStrokeParams,
        points: Vec<[f32; 2]>,
    },
    Undo,
    Redo,
    JumpHistory {
        index: usize,
    },
    FocusWindow,
    ActivateWindow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activation_token: Option<String>,
    },
    DebugUiAction {
        target_id: String,
        action: String,
    },
}

impl ProtocolCommand for EditorCommand {
    fn command_name(&self) -> &'static str {
        match self {
            Self::NewDocument { .. } => "new_document",
            Self::DuplicateDocument { .. } => "duplicate_document",
            Self::CloseDocument { .. } => "close_document",
            Self::SelectDocument { .. } => "select_document",
            Self::RenameDocument { .. } => "rename_document",
            Self::RenameDocumentFile { .. } => "rename_document_file",
            Self::OpenFile { .. } => "open_file",
            Self::ImportLayer { .. } => "import_layer",
            Self::PasteClipboardLayer { .. } => "paste_clipboard_layer",
            Self::PasteIntoSelection { .. } => "paste_into_selection",
            Self::SaveDocument { .. } => "save_document",
            Self::ExportDocument { .. } => "export_document",
            Self::SetActiveTool { .. } => "set_active_tool",
            Self::SetForegroundColor { .. } => "set_foreground_color",
            Self::SetBackgroundColor { .. } => "set_background_color",
            Self::SwapColors => "swap_colors",
            Self::ResetColors => "reset_colors",
            Self::ToggleRulers => "toggle_rulers",
            Self::ToggleGuides => "toggle_guides",
            Self::ToggleLockGuides => "toggle_lock_guides",
            Self::ToggleGrid => "toggle_grid",
            Self::SetGridSpacing { .. } => "set_grid_spacing",
            Self::SetGridOptions { .. } => "set_grid_options",
            Self::ToggleSnap => "toggle_snap",
            Self::SetSnapOptions { .. } => "set_snap_options",
            Self::AddGuide { .. } => "add_guide",
            Self::MoveGuide { .. } => "move_guide",
            Self::RemoveGuide { .. } => "remove_guide",
            Self::ClearGuides => "clear_guides",
            Self::AddEmptyLayer { .. } => "add_empty_layer",
            Self::AddLayerWithOptions { .. } => "add_layer_with_options",
            Self::DeleteLayer { .. } => "delete_layer",
            Self::DuplicateLayer { .. } => "duplicate_layer",
            Self::RenameLayer { .. } => "rename_layer",
            Self::ReorderLayer { .. } => "reorder_layer",
            Self::SelectLayers { .. } => "select_layers",
            Self::SetLayerVisibility { .. } => "set_layer_visibility",
            Self::SetLayerLocked { .. } => "set_layer_locked",
            Self::SetLayerAlphaLock { .. } => "set_layer_alpha_lock",
            Self::SetLayerOpacity { .. } => "set_layer_opacity",
            Self::SetLayerBlendMode { .. } => "set_layer_blend_mode",
            Self::MoveLayer { .. } => "move_layer",
            Self::AddLayerMask { .. } => "add_layer_mask",
            Self::RemoveLayerMask { .. } => "remove_layer_mask",
            Self::ApplyLayerMask { .. } => "apply_layer_mask",
            Self::InvertLayerMask { .. } => "invert_layer_mask",
            Self::SetLayerMaskEnabled { .. } => "set_layer_mask_enabled",
            Self::SetLayerMaskLinked { .. } => "set_layer_mask_linked",
            Self::MoveLayerMask { .. } => "move_layer_mask",
            Self::SetLayerEditTarget { .. } => "set_layer_edit_target",
            Self::LoadSelectionFromMask { .. } => "load_selection_from_mask",
            Self::TransferLayerMask { .. } => "transfer_layer_mask",
            Self::SoloLayerVisibility { .. } => "solo_layer_visibility",
            Self::SetLayerClipped { .. } => "set_layer_clipped",
            Self::SetCanvasBackground { .. } => "set_canvas_background",
            Self::ResizeCanvas { .. } => "resize_canvas",
            Self::ResizeImage { .. } => "resize_image",
            Self::FitLayerToCanvas { .. } => "fit_layer_to_canvas",
            Self::SelectAll => "select_all",
            Self::Deselect => "deselect",
            Self::Reselect => "reselect",
            Self::InvertSelection => "invert_selection",
            Self::ToggleSelectionEdges => "toggle_selection_edges",
            Self::ToggleQuickMask => "toggle_quick_mask",
            Self::SelectRect { .. } => "select_rect",
            Self::SelectEllipse { .. } => "select_ellipse",
            Self::SelectPolygon { .. } => "select_polygon",
            Self::SelectMagicWand { .. } => "select_magic_wand",
            Self::ExpandSelection { .. } => "expand_selection",
            Self::ContractSelection { .. } => "contract_selection",
            Self::OffsetSelection { .. } => "offset_selection",
            Self::MoveSelectedPixels { .. } => "move_selected_pixels",
            Self::LoadSelectionFromLayer { .. } => "load_selection_from_layer",
            Self::SaveSelection { .. } => "save_selection",
            Self::LoadSavedSelection { .. } => "load_saved_selection",
            Self::DeleteSavedSelection { .. } => "delete_saved_selection",
            Self::FeatherSelection { .. } => "feather_selection",
            Self::ClearSelectionPixels => "clear_selection_pixels",
            Self::LayerViaCopy => "layer_via_copy",
            Self::LayerViaCut => "layer_via_cut",
            Self::CropToSelection => "crop_to_selection",
            Self::CropCanvas { .. } => "crop_canvas",
            Self::FillSelection { .. } => "fill_selection",
            Self::AddMaskFromSelection { .. } => "add_mask_from_selection",
            Self::ApplyBrushStroke { .. } => "apply_brush_stroke",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::JumpHistory { .. } => "jump_history",
            Self::FocusWindow => "focus_window",
            Self::ActivateWindow { .. } => "activate_window",
            Self::DebugUiAction { .. } => "debug_ui_action",
        }
    }

    fn journal_paths(&self) -> Vec<&str> {
        match self {
            Self::OpenFile { path }
            | Self::ImportLayer { path }
            | Self::ExportDocument { path, .. } => vec![path.as_str()],
            Self::SaveDocument { path: Some(path) } => vec![path.as_str()],
            _ => Vec::new(),
        }
    }

    fn is_replayable(&self) -> bool {
        !matches!(
            self,
            Self::PasteClipboardLayer { .. }
                | Self::PasteIntoSelection { .. }
                | Self::RenameDocumentFile { .. }
                | Self::DebugUiAction { .. }
                | Self::FocusWindow
                | Self::ActivateWindow { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum EditorQuery {
    State,
    NormalizedState,
    Schema,
    Config,
    Diagnostics,
    SupportedFormats,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EditorEvent {
    StateChanged {
        revision: u64,
    },
    UiActionRequested {
        request_id: String,
        target_id: String,
        action: String,
    },
    ErrorRaised {
        revision: u64,
        error: ProtocolError,
    },
}

pub fn protocol_schemas() -> serde_json::Value {
    serde_json::json!({
        "app": EDITOR_APP_SLUG,
        "command": schemars::schema_for!(EditorCommand),
        "query": schemars::schema_for!(EditorQuery),
        "event": schemars::schema_for!(EditorEvent),
        "state": schemars::schema_for!(EditorState),
        "config": schemars::schema_for!(EditorConfig),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_config_sanitizes_and_protocol_normalizes() {
        let cfg = EditorConfig {
            appearance: AppearanceConfig {
                ui_scale_pct: 999,
                font_scale_pct: 10,
                canvas_bg_custom: "invalid".to_owned(),
                ..Default::default()
            },
            workspace: EditorWorkspaceConfig {
                default_doc_width: 4,
                grid_spacing_px: 1,
                ..Default::default()
            },
            ..Default::default()
        }
        .sanitized();

        assert_eq!(cfg.appearance.ui_scale_pct, 200);
        assert_eq!(cfg.appearance.font_scale_pct, 75);
        assert_eq!(cfg.appearance.canvas_bg_custom, "#202024");
        assert_eq!(cfg.workspace.default_doc_width, 16);
        assert_eq!(cfg.workspace.grid_spacing_px, 4);

        assert!(EditorTool::Move.is_implemented_phase9());
        assert!(EditorTool::Hand.is_implemented_phase9());
        assert!(EditorTool::Zoom.is_implemented_phase9());
        assert!(EditorTool::Brush.is_implemented_phase9());
        assert!(EditorTool::Eraser.is_implemented_phase9());
        assert!(EditorTool::Eyedropper.is_implemented_phase9());
        assert!(EditorTool::Crop.is_implemented_phase9());
        assert!(!EditorTool::Gradient.is_implemented_phase9());
        assert!(EditorTool::SelectRect.is_implemented_phase9());
        assert!(EditorTool::SelectEllipse.is_implemented_phase9());
        assert!(EditorTool::SelectLasso.is_implemented_phase9());
        assert!(EditorTool::SelectPolyLasso.is_implemented_phase9());
        assert!(EditorTool::SelectMagneticLasso.is_implemented_phase9());
        assert!(EditorTool::SelectMagicWand.is_implemented_phase9());

        let state = EditorState {
            revision: 7,
            active_doc_id: Some(DocumentId(1)),
            documents: vec![DocumentSummary {
                id: DocumentId(1),
                title: "Untitled".to_owned(),
                path: Some("/tmp/demo/sample.ora".to_owned()),
                save_path: Some("/tmp/demo/sample.ora".to_owned()),
                width: 1920,
                height: 1080,
                canvas_background: None,
                canvas_background_visible: true,
                dirty: false,
                active_layer_id: None,
                active_edit_target: LayerEditTarget::Pixels,
                selected_layer_ids: Vec::new(),
                layers: Vec::new(),
                history: Vec::new(),
                history_cursor: 0,
                can_undo: false,
                can_redo: false,
                guides: Vec::new(),
                doc_revision: 5,
                selection: None,
                can_reselect: false,
                saved_selections: Vec::new(),
            }],
            ..Default::default()
        };
        let norm = state.normalized();
        assert_eq!(norm.revision, 0);
        assert_eq!(norm.documents[0].path.as_deref(), Some("<path>/sample.ora"));
    }

    #[test]
    fn selection_commands_roundtrip_with_defaults() {
        let cmd: EditorCommand =
            serde_json::from_str(r#"{"op":"select_rect","rect":[1,2,30,40]}"#).unwrap();
        assert_eq!(
            cmd,
            EditorCommand::SelectRect {
                rect: [1, 2, 30, 40],
                mode: SelectionMode::Replace,
                feather_px: 0.0,
            }
        );
        assert_eq!(cmd.command_name(), "select_rect");
        let ell: EditorCommand =
            serde_json::from_str(r#"{"op":"select_ellipse","rect":[0,0,8,8],"mode":"add"}"#)
                .unwrap();
        assert!(matches!(
            ell,
            EditorCommand::SelectEllipse {
                mode: SelectionMode::Add,
                anti_alias: true,
                ..
            }
        ));
        assert!(EditorState::default().show_selection_edges);
        let st: EditorState = serde_json::from_value({
            let mut v = serde_json::to_value(EditorState::default()).unwrap();
            v.as_object_mut().unwrap().remove("show_selection_edges");
            v
        })
        .unwrap();
        assert!(st.show_selection_edges);
        assert!(EditorCommand::SelectAll.is_replayable());
        let poly: EditorCommand = serde_json::from_str(
            r#"{"op":"select_polygon","points":[[0.0,0.0],[10.0,0.0],[10.0,10.0]]}"#,
        )
        .unwrap();
        assert!(matches!(
            poly,
            EditorCommand::SelectPolygon {
                mode: SelectionMode::Replace,
                anti_alias: true,
                ..
            }
        ));
        assert_eq!(poly.command_name(), "select_polygon");
        let wand: EditorCommand =
            serde_json::from_str(r#"{"op":"select_magic_wand","seed_px":[5,6]}"#).unwrap();
        assert!(matches!(
            wand,
            EditorCommand::SelectMagicWand {
                seed_px: [5, 6],
                tolerance: 32,
                contiguous: true,
                sample_all_layers: false,
                anti_alias: true,
                mode: SelectionMode::Replace,
                ..
            }
        ));
        assert_eq!(wand.command_name(), "select_magic_wand");
        assert_eq!(
            EditorCommand::ExpandSelection { radius_px: 4 }.command_name(),
            "expand_selection"
        );
        assert_eq!(
            EditorCommand::ContractSelection { radius_px: 3 }.command_name(),
            "contract_selection"
        );
        assert!(!EditorState::default().quick_mask_mode);
        assert_eq!(
            EditorCommand::ToggleQuickMask.command_name(),
            "toggle_quick_mask"
        );
        let paste_into: EditorCommand =
            serde_json::from_str(r#"{"op":"paste_into_selection"}"#).unwrap();
        assert_eq!(paste_into.command_name(), "paste_into_selection");
        assert!(!paste_into.is_replayable());
        let move_sel: EditorCommand =
            serde_json::from_str(r#"{"op":"move_selected_pixels","dx":12,"dy":-8}"#).unwrap();
        assert_eq!(move_sel.command_name(), "move_selected_pixels");
        assert!(move_sel.is_replayable());
        let crop_cmd: EditorCommand =
            serde_json::from_str(r#"{"op":"crop_canvas","rect":[10,20,310,220]}"#).unwrap();
        assert_eq!(
            crop_cmd,
            EditorCommand::CropCanvas {
                rect: [10, 20, 310, 220],
            }
        );
        assert_eq!(crop_cmd.command_name(), "crop_canvas");
        assert!(crop_cmd.is_replayable());
        let crop_json = serde_json::to_string(&crop_cmd).unwrap();
        let crop_back: EditorCommand = serde_json::from_str(&crop_json).unwrap();
        assert_eq!(crop_cmd, crop_back);
    }

    #[test]
    fn layer_and_mask_commands_roundtrip_with_defaults() {
        // Backwards-compatible add_layer_mask without mode -> RevealAll
        let add_mask_default: EditorCommand =
            serde_json::from_str(r#"{"op":"add_layer_mask","layer_id":1}"#).unwrap();
        assert_eq!(
            add_mask_default,
            EditorCommand::AddLayerMask {
                layer_id: LayerId(1),
                mode: LayerMaskMode::RevealAll,
            }
        );
        assert_eq!(add_mask_default.command_name(), "add_layer_mask");
        assert!(add_mask_default.is_replayable());

        let add_mask_hide: EditorCommand =
            serde_json::from_str(r#"{"op":"add_layer_mask","layer_id":2,"mode":"hide_selection"}"#)
                .unwrap();
        assert_eq!(
            add_mask_hide,
            EditorCommand::AddLayerMask {
                layer_id: LayerId(2),
                mode: LayerMaskMode::HideSelection,
            }
        );

        let add_opts: EditorCommand =
            serde_json::from_str(r#"{"op":"add_layer_with_options"}"#).unwrap();
        assert_eq!(
            add_opts,
            EditorCommand::AddLayerWithOptions {
                name: None,
                blend_mode: BlendMode::Normal,
                opacity: 1.0,
                clipped_to_below: false,
            }
        );
        assert_eq!(add_opts.command_name(), "add_layer_with_options");
        assert!(add_opts.is_replayable());

        let cases = [
            (
                r#"{"op":"apply_layer_mask","layer_id":3}"#,
                "apply_layer_mask",
            ),
            (
                r#"{"op":"invert_layer_mask","layer_id":3}"#,
                "invert_layer_mask",
            ),
            (
                r#"{"op":"set_layer_mask_linked","layer_id":3,"linked":false}"#,
                "set_layer_mask_linked",
            ),
            (
                r#"{"op":"move_layer_mask","layer_id":3,"offset_x":10,"offset_y":-5}"#,
                "move_layer_mask",
            ),
            (
                r#"{"op":"set_layer_edit_target","layer_id":3,"target":"mask"}"#,
                "set_layer_edit_target",
            ),
            (
                r#"{"op":"load_selection_from_mask","layer_id":3}"#,
                "load_selection_from_mask",
            ),
            (
                r#"{"op":"transfer_layer_mask","from_layer_id":1,"to_layer_id":2}"#,
                "transfer_layer_mask",
            ),
            (
                r#"{"op":"solo_layer_visibility","layer_id":4}"#,
                "solo_layer_visibility",
            ),
        ];
        for (raw, expected_name) in cases {
            let cmd: EditorCommand = serde_json::from_str(raw).unwrap();
            assert_eq!(cmd.command_name(), expected_name);
            assert!(cmd.is_replayable());
            let back = serde_json::to_string(&cmd).unwrap();
            let roundtrip: EditorCommand = serde_json::from_str(&back).unwrap();
            assert_eq!(cmd, roundtrip);
        }
    }

    #[test]
    fn brush_stroke_command_roundtrips() {
        let cmd = EditorCommand::ApplyBrushStroke {
            params: BrushStrokeParams::default(),
            points: vec![[10.5, 20.25], [35.0, 42.5]],
        };
        assert_eq!(cmd.command_name(), "apply_brush_stroke");
        assert!(cmd.is_replayable());
        let json = serde_json::to_string(&cmd).unwrap();
        let back: EditorCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(cmd, back);

        let eraser_raw = r#"{"op":"apply_brush_stroke","params":{"kind":"eraser","size_px":16.0,"hardness":0.5,"opacity":0.75,"flow":0.5,"spacing":0.2,"rgba":[0,0,0,255]},"points":[[1.0,2.0]]}"#;
        let eraser_cmd: EditorCommand = serde_json::from_str(eraser_raw).unwrap();
        assert_eq!(eraser_cmd.command_name(), "apply_brush_stroke");
        assert!(eraser_cmd.is_replayable());
        assert!(matches!(
            eraser_cmd,
            EditorCommand::ApplyBrushStroke {
                params: BrushStrokeParams {
                    kind: BrushKind::Eraser,
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn resize_canvas_and_resize_image_roundtrip_with_defaults() {
        // Legacy ResizeCanvas JSON without anchor_x/anchor_y/background deserializes cleanly
        let legacy: EditorCommand =
            serde_json::from_str(r#"{"op":"resize_canvas","width":800,"height":600}"#).unwrap();
        assert_eq!(
            legacy,
            EditorCommand::ResizeCanvas {
                width: 800,
                height: 600,
                anchor_x: 0.0,
                anchor_y: 0.0,
                background: None,
            }
        );
        assert_eq!(legacy.command_name(), "resize_canvas");
        assert!(legacy.is_replayable());

        // Anchored ResizeCanvas with Some(None) (transparent) and Some(Some(rgb)) roundtrip losslessly
        for bg in [None, Some(None), Some(Some([255, 128, 32]))] {
            let cmd = EditorCommand::ResizeCanvas {
                width: 1024,
                height: 768,
                anchor_x: 0.5,
                anchor_y: 1.0,
                background: bg,
            };
            let json = serde_json::to_string(&cmd).unwrap();
            let back: EditorCommand = serde_json::from_str(&json).unwrap();
            assert_eq!(cmd, back);
        }

        // ResizeImage defaults to bicubic + pad_rgba = None
        let img_default: EditorCommand =
            serde_json::from_str(r#"{"op":"resize_image","width":1280,"height":720}"#).unwrap();
        assert_eq!(
            img_default,
            EditorCommand::ResizeImage {
                width: 1280,
                height: 720,
                resample: EditorResample::Bicubic,
                pad_rgba: None,
            }
        );
        assert_eq!(img_default.command_name(), "resize_image");
        assert!(img_default.is_replayable());

        for r in EditorResample::ALL {
            let cmd = EditorCommand::ResizeImage {
                width: 640,
                height: 480,
                resample: r,
                pad_rgba: Some([10, 20, 30, 255]),
            };
            let json = serde_json::to_string(&cmd).unwrap();
            let back: EditorCommand = serde_json::from_str(&json).unwrap();
            assert_eq!(cmd, back);
        }

        assert_eq!(EditorResample::Nearest.label(), "Nearest");
        assert_eq!(EditorResample::Bilinear.label(), "Bilinear");
        assert_eq!(EditorResample::Bicubic.label(), "Bicubic");
        assert_eq!(EditorResample::Gaussian.label(), "Gaussian");
        assert_eq!(EditorResample::Lanczos.label(), "Lanczos");
    }
}
