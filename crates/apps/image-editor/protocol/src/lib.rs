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
    ObjectSelect,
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
    PaintBucket,
    Gradient,
    Liquify,
    Eyedropper,
    Text,
    Shape,
    Pen,
    PathSelect,
}

impl EditorTool {
    pub const fn is_implemented_phase9(self) -> bool {
        matches!(
            self,
            Self::Move
                | Self::ObjectSelect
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
                | Self::PaintBucket
                | Self::Gradient
                | Self::Liquify
                | Self::Eyedropper
                | Self::Text
                | Self::Shape
                | Self::Pen
                | Self::PathSelect
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Move => "Move (legacy alias)",
            Self::ObjectSelect => "Select (V)",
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
            Self::PaintBucket => "Paint Bucket / Fill (G)",
            Self::Gradient => "Gradient (G)",
            Self::Liquify => "Liquify (Shift+X)",
            Self::Eyedropper => "Eyedropper (I)",
            Self::Text => "Text (T)",
            Self::Shape => "Shape (U)",
            Self::Pen => "Pen / Bézier (P)",
            Self::PathSelect => "Path Select (Shift+P)",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::ObjectSelect => "Select",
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
            Self::PaintBucket => "Fill",
            Self::Gradient => "Gradient",
            Self::Liquify => "Liquify",
            Self::Eyedropper => "Eyedropper",
            Self::Text => "Text",
            Self::Shape => "Shape",
            Self::Pen => "Pen",
            Self::PathSelect => "Path Select",
        }
    }
}

/// Gradient geometry shape (ported from Photon legacy / Krita-style).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GradientKind {
    #[default]
    Linear,
    Bilinear,
    Radial,
    Square,
    Conical,
    Spiral,
}

impl GradientKind {
    pub const ALL: [Self; 6] = [
        Self::Linear,
        Self::Bilinear,
        Self::Radial,
        Self::Square,
        Self::Conical,
        Self::Spiral,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Bilinear => "Bilinear",
            Self::Radial => "Radial",
            Self::Square => "Square",
            Self::Conical => "Conical",
            Self::Spiral => "Spiral",
        }
    }
}

/// Gradient repeat policy outside `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GradientRepeat {
    #[default]
    None,
    Forwards,
    Alternating,
}

impl GradientRepeat {
    pub const ALL: [Self; 3] = [Self::None, Self::Forwards, Self::Alternating];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Forwards => "Forwards",
            Self::Alternating => "Alternating",
        }
    }
}

/// Single color/alpha stop along a gradient ramp (`pos` in `[0.0, 1.0]`, `alpha` in `[0.0, 1.0]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GradientStop {
    pub pos: f64,
    pub color: [u8; 3],
    #[serde(default = "default_one_f64")]
    pub alpha: f64,
}

fn default_one_f64() -> f64 {
    1.0
}

fn default_true_val() -> bool {
    true
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_flood_tolerance() -> u8 {
    24
}

/// Liquify warp brush mode (ported from Photon legacy).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiquifyMode {
    #[default]
    Push,
    Bloat,
    Pucker,
    TwirlCw,
    TwirlCcw,
    Reconstruct,
}

impl LiquifyMode {
    pub const ALL: [Self; 6] = [
        Self::Push,
        Self::Bloat,
        Self::Pucker,
        Self::TwirlCw,
        Self::TwirlCcw,
        Self::Reconstruct,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Push => "Push",
            Self::Bloat => "Bloat",
            Self::Pucker => "Pucker",
            Self::TwirlCw => "Twirl CW",
            Self::TwirlCcw => "Twirl CCW",
            Self::Reconstruct => "Reconstruct",
        }
    }
}

fn default_liquify_radius() -> f32 {
    40.0
}

fn default_liquify_strength() -> f32 {
    0.5
}

/// Deterministic parameters for [`EditorCommand::LiquifyStroke`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LiquifyStrokeParams {
    #[serde(default)]
    pub mode: LiquifyMode,
    #[serde(default = "default_liquify_radius")]
    pub radius_px: f32,
    #[serde(default = "default_liquify_strength")]
    pub strength: f32,
}

impl Default for LiquifyStrokeParams {
    fn default() -> Self {
        Self {
            mode: LiquifyMode::Push,
            radius_px: 40.0,
            strength: 0.5,
        }
    }
}

/// Vector Path Boolean operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PathBooleanOp {
    Union,
    Subtract,
    Intersect,
    Exclude,
    Divide,
}

/// Interactive Bézier / path node editing operation executed via `EditVectorPathNodes`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PathNodeOp {
    /// Delete selected anchor node(s), reconnecting adjacent segments.
    Delete,
    /// Delete the segment between two adjacent selected nodes (opens closed path or splits open path).
    DeleteSegment,
    /// Insert a midpoint node on the segment following each selected node (De Casteljau for curves).
    AddMidpoint,
    /// Convert selected node(s) to sharp corner nodes (collapse incoming/outgoing Bézier handles).
    ToCorner,
    /// Convert selected node(s) to smooth Bézier nodes with symmetric tangents.
    ToSmooth,
    /// Fillet/round sharp corner node(s) into smooth circular/cubic arcs of `radius_px`.
    RoundCorner { radius_px: f32 },
    /// Join two selected endpoint nodes (closes one open path or merges two open paths).
    Join,
    /// Break/split path at selected node (opens closed path or splits open path into two items).
    Break,
}

impl PathBooleanOp {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Union => "Union",
            Self::Subtract => "Subtract",
            Self::Intersect => "Intersect",
            Self::Exclude => "Exclude",
            Self::Divide => "Divide",
        }
    }
}

/// Deterministic parameters for [`EditorCommand::DrawGradient`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GradientParams {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub stops: Vec<GradientStop>,
    #[serde(default)]
    pub kind: GradientKind,
    #[serde(default)]
    pub repeat: GradientRepeat,
    #[serde(default)]
    pub blend_mode: BlendMode,
    #[serde(default = "default_one_f32")]
    pub opacity: f32,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default = "default_true_val")]
    pub dither: bool,
}

/// Unique identifier for an item inside a [`LayerKind::Vector`] layer.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct VectorItemId(pub u64);

/// Absolute new transform for a selected vector item (id + full `[a,b,c,d,tx,ty]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VectorItemTransform {
    pub id: VectorItemId,
    #[serde(default)]
    pub transform: [f64; 6],
}

/// Stable identity for one node of a Bézier path, independent of the active layer.
/// `slot` follows [`VectorPathCommand`]: `0` = command endpoint, `1` = first cubic control,
/// `2` = second cubic control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct VectorPathNodeRef {
    pub layer_id: LayerId,
    pub item_id: VectorItemId,
    pub cmd_idx: usize,
    pub slot: u8,
}

/// Absolute node position in the owning item's local geometry coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VectorPathNodeTarget {
    pub layer_id: LayerId,
    pub item_id: VectorItemId,
    pub cmd_idx: usize,
    pub slot: u8,
    pub x: f32,
    pub y: f32,
}

impl VectorPathNodeTarget {
    pub fn node_ref(self) -> VectorPathNodeRef {
        VectorPathNodeRef {
            layer_id: self.layer_id,
            item_id: self.item_id,
            cmd_idx: self.cmd_idx,
            slot: self.slot,
        }
    }
}

/// Stable identity for an editor object. `VectorItemId` is only unique inside one layer,
/// so all object selections carry both the owning layer and the item id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditorObjectRef {
    Layer {
        layer_id: LayerId,
    },
    VectorItem {
        layer_id: LayerId,
        item_id: VectorItemId,
    },
}

impl EditorObjectRef {
    pub const fn layer_id(self) -> LayerId {
        match self {
            Self::Layer { layer_id } | Self::VectorItem { layer_id, .. } => layer_id,
        }
    }
}

/// One target of an object-level move/transform. Layer targets use canvas offsets;
/// vector item targets use the full local affine matrix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ObjectTransformTarget {
    Layer {
        layer_id: LayerId,
        offset_x: i32,
        offset_y: i32,
    },
    VectorItem {
        layer_id: LayerId,
        item_id: VectorItemId,
        transform: [f64; 6],
    },
}

/// Winding rule used when filling vector paths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VectorFillRule {
    #[default]
    NonZero,
    EvenOdd,
}

/// Stroke endpoint cap style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VectorLineCap {
    Butt,
    #[default]
    Round,
    Square,
}

/// Stroke corner join style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VectorLineJoin {
    Miter,
    #[default]
    Round,
    Bevel,
}

/// Stroke alignment relative to the path contour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VectorStrokeAlign {
    #[default]
    Center,
    Inside,
    Outside,
}

/// Stroke style for a [`VectorItem`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VectorStrokeStyle {
    pub rgba: [u8; 4],
    pub width_px: f32,
    #[serde(default)]
    pub cap: VectorLineCap,
    #[serde(default)]
    pub join: VectorLineJoin,
    #[serde(default)]
    pub align: VectorStrokeAlign,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dash_array: Vec<f32>,
}

impl Default for VectorStrokeStyle {
    fn default() -> Self {
        Self {
            rgba: [0, 0, 0, 255],
            width_px: 2.0,
            cap: VectorLineCap::Round,
            join: VectorLineJoin::Round,
            align: VectorStrokeAlign::Center,
            dash_array: Vec::new(),
        }
    }
}

/// Single command in a Cubic Bézier vector path (in layer-local coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum VectorPathCommand {
    MoveTo {
        x: f32,
        y: f32,
    },
    LineTo {
        x: f32,
        y: f32,
    },
    CubicTo {
        cx1: f32,
        cy1: f32,
        cx2: f32,
        cy2: f32,
        x: f32,
        y: f32,
    },
    Close,
}

/// Parametric or Bézier geometry of a [`VectorItem`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum VectorGeometry {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default)]
        corner_radius: f32,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
    },
    Polygon {
        cx: f32,
        cy: f32,
        radius: f32,
        sides: u32,
        #[serde(default)]
        star: bool,
        #[serde(default = "default_star_inner_ratio")]
        inner_radius_ratio: f32,
        #[serde(default)]
        rotation_deg: f32,
    },
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        #[serde(default)]
        arrow_start: bool,
        #[serde(default)]
        arrow_end: bool,
    },
    Path {
        commands: Vec<VectorPathCommand>,
        #[serde(default)]
        closed: bool,
    },
}

fn default_star_inner_ratio() -> f32 {
    0.5
}

pub const IDENTITY_AFFINE_2D: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn default_identity_affine_2d() -> [f64; 6] {
    IDENTITY_AFFINE_2D
}

/// A single parametric shape or Cubic Bézier path inside a Vector Layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VectorItem {
    #[serde(default = "default_vector_item_id")]
    pub id: VectorItemId,
    /// Optional name shown as a virtual child row in the Layers panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Hidden vector items are not rasterized and cannot be selected on canvas.
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Locked vector items stay visible but cannot be edited or canvas-selected.
    #[serde(default)]
    pub locked: bool,
    pub geometry: VectorGeometry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_rgba: Option<[u8; 4]>,
    #[serde(default)]
    pub fill_rule: VectorFillRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<VectorStrokeStyle>,
    /// Local 2D affine matrix `[a, b, c, d, tx, ty]` mapping `(x, y) -> (a*x + c*y + tx, b*x + d*y + ty)`.
    #[serde(default = "default_identity_affine_2d")]
    pub transform: [f64; 6],
}

fn default_vector_item_id() -> VectorItemId {
    VectorItemId(0)
}

impl Default for VectorItem {
    fn default() -> Self {
        Self {
            id: VectorItemId(0),
            name: None,
            visible: true,
            locked: false,
            geometry: VectorGeometry::Path {
                commands: Vec::new(),
                closed: false,
            },
            fill_rgba: None,
            fill_rule: VectorFillRule::NonZero,
            stroke: None,
            transform: IDENTITY_AFFINE_2D,
        }
    }
}

/// Lossless rigid transform operation (exact pixel permutation, zero resampling blur).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QuickTransformKind {
    Rotate90Cw,
    Rotate90Ccw,
    Rotate180,
    FlipHorizontal,
    FlipVertical,
}

impl QuickTransformKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rotate90Cw => "Rotate 90° CW",
            Self::Rotate90Ccw => "Rotate 90° CCW",
            Self::Rotate180 => "Rotate 180°",
            Self::FlipHorizontal => "Flip Horizontal",
            Self::FlipVertical => "Flip Vertical",
        }
    }
}

/// Scope targeted by a Transform command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransformTargetKind {
    /// Transforms the active layer (or selected layers / active floating selection pixels).
    #[default]
    ActiveLayerOrSelection,
    /// Transforms only the active `SelectionMask` without modifying layer pixels.
    SelectionOnly,
}

/// Geometric transform specification (0 pixel payload, deterministic for headless replay).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TransformSpec {
    /// 2D Affine matrix `[a, b, c, d, tx, ty]` mapping canvas `(x, y) -> (a*x + c*y + tx, b*x + d*y + ty)`.
    Affine { matrix: [f64; 6] },
    /// Projective 2D Homography mapping `src_rect = [x0, y0, x1, y1]` corners (TL, TR, BR, BL)
    /// onto convex destination quad `dst_quad = [tl, tr, br, bl]`.
    Homography {
        src_rect: [f64; 4],
        dst_quad: [[f64; 2]; 4],
    },
    /// Non-linear 3×3 Bicubic Bézier Mesh Warp (`4×4 = 16` row-major control points in canvas space).
    MeshWarp {
        src_rect: [f64; 4],
        grid: [[f64; 2]; 16],
    },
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

/// Horizontal text alignment for [`TextLayerSpec`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Parametric text layer specification (pure data, deterministic rasterization in `editor-core`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TextLayerSpec {
    pub text: String,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_text_color")]
    pub color: [u8; 4],
    #[serde(default)]
    pub align: TextAlign,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    #[serde(default)]
    pub letter_spacing: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<f32>,
}

impl Default for TextLayerSpec {
    fn default() -> Self {
        Self {
            text: "Text".to_owned(),
            x: 32.0,
            y: 64.0,
            font_size: 48.0,
            color: [255, 255, 255, 255],
            align: TextAlign::Left,
            bold: false,
            italic: false,
            line_height: 1.25,
            letter_spacing: 0.0,
            max_width: None,
        }
    }
}

fn default_font_size() -> f32 {
    48.0
}

fn default_text_color() -> [u8; 4] {
    [255, 255, 255, 255]
}

fn default_line_height() -> f32 {
    1.25
}

/// One-click histogram-based automatic adjustments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AutoAdjustmentKind {
    AutoTone,
    AutoContrast,
    AutoColor,
}

impl AutoAdjustmentKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoTone => "Auto Tone",
            Self::AutoContrast => "Auto Contrast",
            Self::AutoColor => "Auto Color",
        }
    }
}

/// Control point for Curves adjustment (`x`, `y` normalized in `0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CurvePoint {
    pub x: f32,
    pub y: f32,
}

/// Per-channel Levels specification.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LevelsChannelSpec {
    #[serde(default)]
    pub input_black: u8,
    #[serde(default = "default_one")]
    pub gamma: f32,
    #[serde(default = "default_255")]
    pub input_white: u8,
    #[serde(default)]
    pub output_black: u8,
    #[serde(default = "default_255")]
    pub output_white: u8,
}

impl Default for LevelsChannelSpec {
    fn default() -> Self {
        Self {
            input_black: 0,
            gamma: 1.0,
            input_white: 255,
            output_black: 0,
            output_white: 255,
        }
    }
}

fn default_255() -> u8 {
    255
}

fn default_identity_curve() -> Vec<CurvePoint> {
    vec![CurvePoint { x: 0.0, y: 0.0 }, CurvePoint { x: 1.0, y: 1.0 }]
}

/// Parametric tone & color adjustment specification.
/// Shared between destructive `ApplyColorAdjustment` and non-destructive `LayerKind::Adjustment`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdjustmentSpec {
    BrightnessContrast {
        #[serde(default)]
        brightness: f32,
        #[serde(default)]
        contrast: f32,
        #[serde(default)]
        use_legacy: bool,
    },
    Exposure {
        #[serde(default)]
        exposure: f32,
        #[serde(default)]
        offset: f32,
        #[serde(default = "default_one")]
        gamma: f32,
    },
    HueSaturation {
        #[serde(default)]
        hue: f32,
        #[serde(default)]
        saturation: f32,
        #[serde(default)]
        lightness: f32,
        #[serde(default)]
        colorize: bool,
    },
    ColorBalance {
        #[serde(default)]
        shadows: [f32; 3],
        #[serde(default)]
        midtones: [f32; 3],
        #[serde(default)]
        highlights: [f32; 3],
        #[serde(default = "default_true")]
        preserve_luminosity: bool,
    },
    Vibrance {
        #[serde(default)]
        vibrance: f32,
        #[serde(default)]
        saturation: f32,
    },
    Levels {
        #[serde(default)]
        rgb: LevelsChannelSpec,
        #[serde(default)]
        red: LevelsChannelSpec,
        #[serde(default)]
        green: LevelsChannelSpec,
        #[serde(default)]
        blue: LevelsChannelSpec,
    },
    Curves {
        #[serde(default = "default_identity_curve")]
        rgb: Vec<CurvePoint>,
        #[serde(default = "default_identity_curve")]
        red: Vec<CurvePoint>,
        #[serde(default = "default_identity_curve")]
        green: Vec<CurvePoint>,
        #[serde(default = "default_identity_curve")]
        blue: Vec<CurvePoint>,
    },
    BlackAndWhite {
        #[serde(default = "default_bw_red")]
        reds: f32,
        #[serde(default = "default_bw_yellow")]
        yellows: f32,
        #[serde(default = "default_bw_green")]
        greens: f32,
        #[serde(default = "default_bw_cyan")]
        cyans: f32,
        #[serde(default = "default_bw_blue")]
        blues: f32,
        #[serde(default = "default_bw_magenta")]
        magentas: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<[u8; 3]>,
    },
    Invert,
    Desaturate,
    Threshold {
        #[serde(default = "default_128")]
        level: u8,
    },
    Posterize {
        #[serde(default = "default_posterize_levels")]
        levels: u8,
    },
}

fn default_bw_red() -> f32 {
    40.0
}
fn default_bw_yellow() -> f32 {
    60.0
}
fn default_bw_green() -> f32 {
    40.0
}
fn default_bw_cyan() -> f32 {
    60.0
}
fn default_bw_blue() -> f32 {
    20.0
}
fn default_bw_magenta() -> f32 {
    80.0
}
fn default_128() -> u8 {
    128
}
fn default_posterize_levels() -> u8 {
    4
}

impl AdjustmentSpec {
    pub const fn label(&self) -> &'static str {
        match self {
            Self::BrightnessContrast { .. } => "Brightness / Contrast",
            Self::Exposure { .. } => "Exposure",
            Self::HueSaturation { .. } => "Hue / Saturation",
            Self::ColorBalance { .. } => "Color Balance",
            Self::Vibrance { .. } => "Vibrance",
            Self::Levels { .. } => "Levels",
            Self::Curves { .. } => "Curves",
            Self::BlackAndWhite { .. } => "Black & White",
            Self::Invert => "Invert",
            Self::Desaturate => "Desaturate",
            Self::Threshold { .. } => "Threshold",
            Self::Posterize { .. } => "Posterize",
        }
    }

    pub const fn supports_mask_target(&self) -> bool {
        matches!(
            self,
            Self::BrightnessContrast { .. }
                | Self::Exposure { .. }
                | Self::Levels { .. }
                | Self::Curves { .. }
                | Self::Invert
                | Self::Threshold { .. }
                | Self::Posterize { .. }
        )
    }

    pub fn default_brightness_contrast() -> Self {
        Self::BrightnessContrast {
            brightness: 0.0,
            contrast: 0.0,
            use_legacy: false,
        }
    }

    pub fn default_exposure() -> Self {
        Self::Exposure {
            exposure: 0.0,
            offset: 0.0,
            gamma: 1.0,
        }
    }

    pub fn default_hue_saturation() -> Self {
        Self::HueSaturation {
            hue: 0.0,
            saturation: 0.0,
            lightness: 0.0,
            colorize: false,
        }
    }

    pub fn default_color_balance() -> Self {
        Self::ColorBalance {
            shadows: [0.0; 3],
            midtones: [0.0; 3],
            highlights: [0.0; 3],
            preserve_luminosity: true,
        }
    }

    pub fn default_vibrance() -> Self {
        Self::Vibrance {
            vibrance: 0.0,
            saturation: 0.0,
        }
    }

    pub fn default_curves() -> Self {
        Self::Curves {
            rgb: default_identity_curve(),
            red: default_identity_curve(),
            green: default_identity_curve(),
            blue: default_identity_curve(),
        }
    }

    pub fn default_levels() -> Self {
        Self::Levels {
            rgb: LevelsChannelSpec::default(),
            red: LevelsChannelSpec::default(),
            green: LevelsChannelSpec::default(),
            blue: LevelsChannelSpec::default(),
        }
    }

    pub fn default_black_and_white() -> Self {
        Self::BlackAndWhite {
            reds: default_bw_red(),
            yellows: default_bw_yellow(),
            greens: default_bw_green(),
            cyans: default_bw_cyan(),
            blues: default_bw_blue(),
            magentas: default_bw_magenta(),
            tint: None,
        }
    }
}

/// Deterministic spatial / stylize filter specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilterSpec {
    GaussianBlur {
        radius: f32,
    },
    BoxBlur {
        radius: u32,
    },
    MotionBlur {
        angle_deg: f32,
        distance: f32,
    },
    UnsharpMask {
        amount: f32,
        radius: f32,
        #[serde(default)]
        threshold: u8,
    },
    Sharpen {
        #[serde(default = "default_one")]
        strength: f32,
    },
    HighPass {
        radius: f32,
    },
    AddNoise {
        amount: f32,
        #[serde(default = "default_true")]
        gaussian: bool,
        #[serde(default)]
        monochromatic: bool,
        #[serde(default)]
        seed: u64,
    },
    Median {
        radius: u32,
    },
    Mosaic {
        cell_size: u32,
    },
    Vignette {
        amount: f32,
        #[serde(default = "default_vignette_midpoint")]
        midpoint: f32,
        #[serde(default = "default_vignette_feather")]
        feather: f32,
    },
}

fn default_vignette_midpoint() -> f32 {
    50.0
}

fn default_vignette_feather() -> f32 {
    50.0
}

impl FilterSpec {
    pub const fn label(&self) -> &'static str {
        match self {
            Self::GaussianBlur { .. } => "Gaussian Blur",
            Self::BoxBlur { .. } => "Box Blur",
            Self::MotionBlur { .. } => "Motion Blur",
            Self::UnsharpMask { .. } => "Unsharp Mask",
            Self::Sharpen { .. } => "Sharpen",
            Self::HighPass { .. } => "High Pass",
            Self::AddNoise { .. } => "Add Noise",
            Self::Median { .. } => "Median",
            Self::Mosaic { .. } => "Mosaic",
            Self::Vignette { .. } => "Vignette",
        }
    }

    pub const fn supports_mask_target(&self) -> bool {
        !matches!(self, Self::Vignette { .. })
    }
}

/// Alignment edge/center operation for [`EditorCommand::AlignLayers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignKind {
    Left,
    CenterX,
    Right,
    Top,
    CenterY,
    Bottom,
}

impl AlignKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Align Left Edges",
            Self::CenterX => "Align Horizontal Centers",
            Self::Right => "Align Right Edges",
            Self::Top => "Align Top Edges",
            Self::CenterY => "Align Vertical Centers",
            Self::Bottom => "Align Bottom Edges",
        }
    }
}

/// Reference bounding box used for Align/Distribute operations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AlignReference {
    #[default]
    Auto,
    Canvas,
    Selection,
    KeyObject {
        layer_id: LayerId,
    },
}

/// Reference bounding box for object-level Align/Distribute (`VectorItem`s).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ObjectAlignReference {
    /// Selection bbox if a pixel Selection is active, else union bbox of >= 2 objects,
    /// else canvas.
    #[default]
    Auto,
    Canvas,
    Selection,
    KeyObject {
        item_id: VectorItemId,
    },
}

/// Distribution edge/center operation for [`EditorCommand::DistributeLayers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DistributeKind {
    Left,
    CenterX,
    Right,
    Top,
    CenterY,
    Bottom,
}

impl DistributeKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Distribute Left Edges",
            Self::CenterX => "Distribute Horizontal Centers",
            Self::Right => "Distribute Right Edges",
            Self::Top => "Distribute Top Edges",
            Self::CenterY => "Distribute Vertical Centers",
            Self::Bottom => "Distribute Bottom Edges",
        }
    }
}

/// Axis for equal-gap spacing distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignAxis {
    Horizontal,
    Vertical,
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

/// Lightweight description of one virtual child object inside a Vector Layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VectorItemSummary {
    pub id: VectorItemId,
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub locked: bool,
}

/// Optional per-layer extensible properties (Fill Opacity, Color Tag, Blend-If ranges,
/// and custom key-value metadata for future Layer Styles / Blending / Plugin extensions).
/// Layers without custom properties keep `None` for zero overhead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LayerProperties {
    /// Pixel fill opacity (`0.0..=1.0`), distinct from overall layer `opacity` (future Layer Styles).
    #[serde(default = "default_one_f32")]
    pub fill_opacity: f32,
    /// Optional layer color tag `[r, g, b]` shown in Layers / Properties.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_tag: Option<[u8; 3]>,
    /// Reserved for Blend-If luminance clipping (this layer `[min, max]`, underlying `[min, max]`).
    #[serde(default)]
    pub blend_if_enabled: bool,
    #[serde(default = "default_full_u8_range")]
    pub blend_if_this_range: [u8; 2],
    #[serde(default = "default_full_u8_range")]
    pub blend_if_underlying_range: [u8; 2],
    /// Extensible key-value bag for future layer effects / plugin metadata.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub custom: std::collections::BTreeMap<String, String>,
}

fn default_full_u8_range() -> [u8; 2] {
    [0, 255]
}

impl Default for LayerProperties {
    fn default() -> Self {
        Self {
            fill_opacity: 1.0,
            color_tag: None,
            blend_if_enabled: false,
            blend_if_this_range: [0, 255],
            blend_if_underlying_range: [0, 255],
            custom: std::collections::BTreeMap::new(),
        }
    }
}

impl LayerProperties {
    pub fn is_default(&self) -> bool {
        (self.fill_opacity - 1.0).abs() < 1e-4
            && self.color_tag.is_none()
            && !self.blend_if_enabled
            && self.blend_if_this_range == [0, 255]
            && self.blend_if_underlying_range == [0, 255]
            && self.custom.is_empty()
    }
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
    #[serde(default)]
    pub vector_item_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vector_items: Vec<VectorItemSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjustment_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_px: Option<[i32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties: Option<LayerProperties>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<LayerId>,
    #[serde(default = "default_true")]
    pub group_expanded: bool,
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
            active_tool: EditorTool::ObjectSelect,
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

/// Placement of a selection stroke relative to the marching-ants boundary (Photoshop `Edit > Stroke…`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectionStrokePosition {
    Inside,
    #[default]
    Center,
    Outside,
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
    /// Stroke the active selection boundary on the active raster layer (or mask).
    StrokeSelection {
        rgba: [u8; 4],
        width_px: f32,
        #[serde(default)]
        position: SelectionStrokePosition,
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
    /// Adds a new empty `LayerKind::Vector` layer above the active layer.
    AddVectorLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Adds a [`VectorItem`] to `layer_id` (or to the active vector layer; if the active layer
    /// is not a vector layer, or `force_new_layer` is `true`, creates a new Vector Layer automatically).
    AddVectorItem {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer_id: Option<LayerId>,
        item: VectorItem,
        #[serde(default)]
        force_new_layer: bool,
    },
    /// Replaces an existing [`VectorItem`] (matching `item.id`) on a Vector Layer.
    /// Consecutive calls sharing `gesture_id` coalesce into a single Undo step.
    UpdateVectorItem {
        layer_id: LayerId,
        item: VectorItem,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Moves Bézier anchors/control points on one or more Vector Layers in one Undo step.
    /// Consecutive calls sharing `gesture_id` coalesce into a single Undo step.
    MoveVectorPathNodes {
        #[serde(default)]
        nodes: Vec<VectorPathNodeTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Removes a [`VectorItem`] by ID from a Vector Layer.
    DeleteVectorItem {
        layer_id: LayerId,
        item_id: VectorItemId,
    },
    /// Replaces the transforms of several `VectorItem`s on a Vector Layer in 1 Undo step.
    /// Consecutive calls sharing `gesture_id` coalesce into a single Undo step.
    TransformVectorItems {
        layer_id: LayerId,
        #[serde(default)]
        transforms: Vec<VectorItemTransform>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Aligns the given `VectorItem`s on `layer_id` (1 Undo step).
    AlignVectorItems {
        layer_id: LayerId,
        #[serde(default)]
        item_ids: Vec<VectorItemId>,
        kind: AlignKind,
        #[serde(default)]
        reference: ObjectAlignReference,
    },
    /// Distributes the given `VectorItem`s evenly by edges/centers (1 Undo step).
    DistributeVectorItems {
        layer_id: LayerId,
        #[serde(default)]
        item_ids: Vec<VectorItemId>,
        kind: DistributeKind,
    },
    /// Distributes the given `VectorItem`s with equal gaps (or fixed `gap_px`) along `axis`.
    DistributeVectorItemSpacing {
        layer_id: LayerId,
        #[serde(default)]
        item_ids: Vec<VectorItemId>,
        axis: AlignAxis,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap_px: Option<i32>,
    },
    /// Removes several `VectorItem`s by ID from a Vector Layer (1 Undo step).
    DeleteVectorItems {
        layer_id: LayerId,
        #[serde(default)]
        item_ids: Vec<VectorItemId>,
    },
    /// Renames a virtual child object in the Layers panel (1 Undo step).
    RenameVectorItem {
        layer_id: LayerId,
        item_id: VectorItemId,
        name: String,
    },
    /// Toggles visibility of one vector child object (1 Undo step).
    SetVectorItemVisible {
        layer_id: LayerId,
        item_id: VectorItemId,
        visible: bool,
    },
    /// Toggles lock state of one vector child object (1 Undo step).
    SetVectorItemLocked {
        layer_id: LayerId,
        item_id: VectorItemId,
        locked: bool,
    },
    /// Moves one vector child object to a new z-order index (1 Undo step).
    ReorderVectorItem {
        layer_id: LayerId,
        item_id: VectorItemId,
        new_index: usize,
    },
    /// Moves/transforms a cross-layer object selection in 1 Undo step.
    TransformObjects {
        #[serde(default)]
        targets: Vec<ObjectTransformTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Deletes a cross-layer object selection in 1 Undo step.
    DeleteObjects {
        #[serde(default)]
        objects: Vec<EditorObjectRef>,
    },
    /// Converts a `LayerKind::Vector` layer into a `LayerKind::Raster` layer in 1 Undo step.
    RasterizeLayer {
        layer_id: LayerId,
    },
    /// Rasterizes a [`VectorItem`] directly onto the active raster layer (for Shape/Pen `Pixels` mode).
    RasterizeShapeToLayer {
        item: VectorItem,
    },
    /// Rasterizes a [`VectorItem`] into a new Paint Layer atomically (1 Undo step).
    RasterizeShapeToNewLayer {
        item: VectorItem,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Converts a Cubic Bézier path into a `SelectionMask` (with feather & anti-alias).
    ConvertPathToSelection {
        commands: Vec<VectorPathCommand>,
        #[serde(default)]
        closed: bool,
        #[serde(default)]
        mode: SelectionMode,
        #[serde(default)]
        feather_px: f32,
        #[serde(default = "default_true")]
        anti_alias: bool,
    },
    /// Strokes a Cubic Bézier path onto the active raster layer (or mask) using `BrushStrokeParams`.
    StrokePathWithBrush {
        commands: Vec<VectorPathCommand>,
        #[serde(default)]
        closed: bool,
        params: BrushStrokeParams,
    },
    /// Flood-fills matching pixels from `(x, y)` on the active raster layer or layer mask
    /// (honors `SelectionMask`, `alpha_lock`, `BlendMode`, contiguous vs global, sample all layers).
    FloodFill {
        x: i32,
        y: i32,
        rgba: [u8; 4],
        #[serde(default = "default_one_f32")]
        opacity: f32,
        #[serde(default = "default_flood_tolerance")]
        tolerance: u8,
        #[serde(default = "default_true_val")]
        contiguous: bool,
        #[serde(default)]
        sample_all_layers: bool,
        #[serde(default)]
        blend_mode: BlendMode,
    },
    /// Renders a multi-stop gradient onto the active raster layer or layer mask
    /// (honors `SelectionMask`, `alpha_lock`, `BlendMode`, Bayer 4×4 dithering).
    DrawGradient {
        params: GradientParams,
    },
    /// Applies a Liquify warp stroke (`Push`, `Bloat`, `Pucker`, `TwirlCw`, `TwirlCcw`, `Reconstruct`)
    /// onto the active raster layer (honors `SelectionMask`, `alpha_lock`, `locked`).
    LiquifyStroke {
        points: Vec<[f64; 2]>,
        params: LiquifyStrokeParams,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Execute a node-level path editing operation (Delete, AddMidpoint, ToCorner, ToSmooth,
    /// RoundCorner, Join, Break) on selected Bézier path node(s) as one atomic undoable step.
    EditVectorPathNodes {
        layer_id: LayerId,
        nodes: Vec<VectorPathNodeRef>,
        node_op: PathNodeOp,
    },
    /// Applies a Boolean path operation (`Union`, `Subtract`, `Intersect`, `Exclude`, `Divide`)
    /// across `>= 2` selected vector items on `layer_id`.
    BooleanVectorPaths {
        layer_id: LayerId,
        item_ids: Vec<VectorItemId>,
        boolean_op: PathBooleanOp,
    },
    /// Converts a vector item's stroke into a filled outline path.
    StrokeVectorItemToPath {
        layer_id: LayerId,
        item_id: VectorItemId,
    },
    /// Reverses the winding / command direction of a vector path item.
    ReverseVectorPath {
        layer_id: LayerId,
        item_id: VectorItemId,
    },
    /// Simplifies a vector path item using Ramer-Douglas-Peucker tolerance (`tolerance_px`).
    SimplifyVectorPath {
        layer_id: LayerId,
        item_id: VectorItemId,
        tolerance_px: f32,
    },
    /// Creates `steps` interpolated intermediate vector items blending geometry and fill/stroke
    /// colors between `item_a` and `item_b`.
    BlendVectorItems {
        layer_id: LayerId,
        item_a: VectorItemId,
        item_b: VectorItemId,
        steps: u32,
    },
    /// Applies a lossless rigid transform (`Rotate 90°/180°`, `Flip H/V`) to the target.
    QuickTransformLayer {
        kind: QuickTransformKind,
        #[serde(default)]
        target: TransformTargetKind,
    },
    /// Commits a 2D Affine or Projective Homography transform onto the target.
    CommitTransform {
        spec: TransformSpec,
        #[serde(default)]
        resample: EditorResample,
        #[serde(default)]
        target: TransformTargetKind,
    },
    /// Rotates or flips the entire document (canvas dimensions, all layers, masks, guides, selection).
    RotateImageDocument {
        kind: QuickTransformKind,
    },
    /// Adds a new parametric `LayerKind::Text` layer above the active layer.
    AddTextLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        spec: TextLayerSpec,
    },
    /// Updates an existing `LayerKind::Text` layer's text/style properties.
    UpdateTextLayer {
        layer_id: LayerId,
        spec: TextLayerSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Adds a new non-destructive `LayerKind::Adjustment` layer (0 pixel tiles, default RevealAll mask).
    AddAdjustmentLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        spec: AdjustmentSpec,
    },
    /// Updates an existing `LayerKind::Adjustment` layer's parameters (coalesced via `gesture_id`).
    UpdateAdjustmentLayer {
        layer_id: LayerId,
        spec: AdjustmentSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Create a Layer Group (`LayerKind::Group`) and optionally parent `member_ids` into it.
    AddLayerGroup {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        member_ids: Vec<LayerId>,
    },
    /// Move a layer into a Layer Group (`Some(group_id)`) or back to root (`None`).
    SetLayerParent {
        layer_id: LayerId,
        parent_id: Option<LayerId>,
    },
    /// Toggle a Layer Group's expanded/collapsed state in the Layers tree.
    SetGroupExpanded {
        layer_id: LayerId,
        expanded: bool,
    },
    /// Updates optional per-layer [`LayerProperties`] (coalesced via `gesture_id`).
    SetLayerProperties {
        layer_id: LayerId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        properties: Option<LayerProperties>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gesture_id: Option<String>,
    },
    /// Applies a 1-click histogram auto adjustment (`AutoTone`, `AutoContrast`, `AutoColor`).
    ApplyAutoAdjustment {
        kind: AutoAdjustmentKind,
    },
    /// Applies a tone/color adjustment destructively to the active layer (respects Selection & Mask target).
    ApplyColorAdjustment {
        spec: AdjustmentSpec,
    },
    /// Applies a spatial/stylize filter destructively to the active layer (respects Selection & Mask target).
    ApplyFilter {
        spec: FilterSpec,
    },
    /// Aligns the given layers (or active/selected layers if empty) to `reference` (atomic Batch Undo).
    AlignLayers {
        #[serde(default)]
        layer_ids: Vec<LayerId>,
        kind: AlignKind,
        #[serde(default)]
        reference: AlignReference,
    },
    /// Distributes the given layers evenly along edges/centers (atomic Batch Undo).
    DistributeLayers {
        #[serde(default)]
        layer_ids: Vec<LayerId>,
        kind: DistributeKind,
        #[serde(default)]
        reference: AlignReference,
    },
    /// Distributes the given layers with equal gaps (or fixed `gap_px`) along `axis` (atomic Batch Undo).
    DistributeLayerSpacing {
        #[serde(default)]
        layer_ids: Vec<LayerId>,
        axis: AlignAxis,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap_px: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key_layer_id: Option<LayerId>,
    },
    /// Moves a layer so that its normalized anchor point `(anchor_x, anchor_y)` lands on `(x, y)`.
    SetLayerPosition {
        layer_id: LayerId,
        #[serde(default)]
        anchor_x: f32,
        #[serde(default)]
        anchor_y: f32,
        x: i32,
        y: i32,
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
            Self::StrokeSelection { .. } => "stroke_selection",
            Self::AddMaskFromSelection { .. } => "add_mask_from_selection",
            Self::ApplyBrushStroke { .. } => "apply_brush_stroke",
            Self::AddVectorLayer { .. } => "add_vector_layer",
            Self::AddVectorItem { .. } => "add_vector_item",
            Self::MoveVectorPathNodes { .. } => "move_vector_path_nodes",
            Self::UpdateVectorItem { .. } => "update_vector_item",
            Self::DeleteVectorItem { .. } => "delete_vector_item",
            Self::TransformVectorItems { .. } => "transform_vector_items",
            Self::AlignVectorItems { .. } => "align_vector_items",
            Self::DistributeVectorItems { .. } => "distribute_vector_items",
            Self::DistributeVectorItemSpacing { .. } => "distribute_vector_item_spacing",
            Self::DeleteVectorItems { .. } => "delete_vector_items",
            Self::RenameVectorItem { .. } => "rename_vector_item",
            Self::SetVectorItemVisible { .. } => "set_vector_item_visible",
            Self::SetVectorItemLocked { .. } => "set_vector_item_locked",
            Self::ReorderVectorItem { .. } => "reorder_vector_item",
            Self::TransformObjects { .. } => "transform_objects",
            Self::DeleteObjects { .. } => "delete_objects",
            Self::RasterizeLayer { .. } => "rasterize_layer",
            Self::RasterizeShapeToLayer { .. } => "rasterize_shape_to_layer",
            Self::RasterizeShapeToNewLayer { .. } => "rasterize_shape_to_new_layer",
            Self::ConvertPathToSelection { .. } => "convert_path_to_selection",
            Self::StrokePathWithBrush { .. } => "stroke_path_with_brush",
            Self::FloodFill { .. } => "flood_fill",
            Self::DrawGradient { .. } => "draw_gradient",
            Self::LiquifyStroke { .. } => "liquify_stroke",
            Self::EditVectorPathNodes { .. } => "edit_vector_path_nodes",
            Self::BooleanVectorPaths { .. } => "boolean_vector_paths",
            Self::StrokeVectorItemToPath { .. } => "stroke_vector_item_to_path",
            Self::ReverseVectorPath { .. } => "reverse_vector_path",
            Self::SimplifyVectorPath { .. } => "simplify_vector_path",
            Self::BlendVectorItems { .. } => "blend_vector_items",
            Self::QuickTransformLayer { .. } => "quick_transform_layer",
            Self::CommitTransform { .. } => "commit_transform",
            Self::RotateImageDocument { .. } => "rotate_image_document",
            Self::AddTextLayer { .. } => "add_text_layer",
            Self::UpdateTextLayer { .. } => "update_text_layer",
            Self::AddAdjustmentLayer { .. } => "add_adjustment_layer",
            Self::UpdateAdjustmentLayer { .. } => "update_adjustment_layer",
            Self::AddLayerGroup { .. } => "add_layer_group",
            Self::SetLayerParent { .. } => "set_layer_parent",
            Self::SetGroupExpanded { .. } => "set_group_expanded",
            Self::SetLayerProperties { .. } => "set_layer_properties",
            Self::ApplyAutoAdjustment { .. } => "apply_auto_adjustment",
            Self::ApplyColorAdjustment { .. } => "apply_color_adjustment",
            Self::ApplyFilter { .. } => "apply_filter",
            Self::AlignLayers { .. } => "align_layers",
            Self::DistributeLayers { .. } => "distribute_layers",
            Self::DistributeLayerSpacing { .. } => "distribute_layer_spacing",
            Self::SetLayerPosition { .. } => "set_layer_position",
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
        assert!(EditorTool::ObjectSelect.is_implemented_phase9());
        assert!(EditorTool::Hand.is_implemented_phase9());
        assert!(EditorTool::Zoom.is_implemented_phase9());
        assert!(EditorTool::Brush.is_implemented_phase9());
        assert!(EditorTool::Eraser.is_implemented_phase9());
        assert!(EditorTool::Eyedropper.is_implemented_phase9());
        assert!(EditorTool::Crop.is_implemented_phase9());
        assert!(EditorTool::PaintBucket.is_implemented_phase9());
        assert!(EditorTool::Gradient.is_implemented_phase9());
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
