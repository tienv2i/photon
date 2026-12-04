//! Lightweight CLI controller (`photon-image-editorctl`) for
//! controlling `photon-image-editor` (GUI) or `photon-image-editor-headless`,
//! plus offline management of Editor's independent `config.json`.
//!
//! Zero GUI, image decoder, or actor runtime dependencies.
//! MCP is served by the unified L1 Code Mode gateway (`photon-mcp`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use comp_open::{
    SUPPORTED_IMAGE_SPECS, all_supported_extensions, editor_export_extensions,
    editor_open_extensions,
};
use editor_protocol::{
    AdjustmentSpec, AlignAxis, AlignKind, AlignReference, AutoAdjustmentKind, BlendMode, BrushKind,
    BrushStrokeParams, DistributeKind, DocumentId, EDITOR_APP_ID_BASE, EDITOR_APP_SLUG,
    EDITOR_DISPLAY_NAME, EDITOR_ENV_PREFIX, EditorCommand, EditorConfig, EditorEvent, EditorQuery,
    EditorResample, EditorTool, FilterSpec, LayerEditTarget, LayerId, LayerMaskMode,
    ObjectAlignReference, QuickTransformKind, SelectionMode, TextAlign, TextLayerSpec,
    TransformSpec, TransformTargetKind, VectorItem, VectorItemId,
};
use fw_automation::{parse_scenario, run_scenario_over_ipc};
use fw_cli::{CommonCliArgs, next_req_id, print_ipc_response, print_json};
use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use fw_observe::{
    DebugRequest, DebugResponse, GuiActionRequest, ResizeUnit, ScreenshotRequest,
    WindowControlAction, WindowControlRequest, WindowResizeRequest,
};
use fw_protocol::{ClientKind, Envelope, PROTOCOL_VERSION};
use fw_storage::{
    AppBranding, AppPaths, load_json_or_recover, resolve_app_config_path, resolve_app_identity,
    write_bytes_atomically, write_json_atomically,
};
use serde_json::{Value, json};

#[derive(Debug, Parser)]
#[command(
    name = "photon-image-editorctl",
    version,
    about = "CLI controller for Photon Editor (MCP served by photon-mcp)"
)]
struct Cli {
    #[command(flatten)]
    common: CommonCliArgs,

    #[command(subcommand)]
    command: SubCmd,
}

impl std::ops::Deref for Cli {
    type Target = CommonCliArgs;
    fn deref(&self) -> &Self::Target {
        &self.common
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum QueryTarget {
    State,
    NormalizedState,
    Schema,
    Config,
    Diagnostics,
    SupportedFormats,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTool {
    Move,
    ObjectSelect,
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

impl From<CliTool> for EditorTool {
    fn from(v: CliTool) -> Self {
        match v {
            CliTool::Move => Self::Move,
            CliTool::ObjectSelect => Self::ObjectSelect,
            CliTool::Hand => Self::Hand,
            CliTool::Zoom => Self::Zoom,
            CliTool::SelectRect => Self::SelectRect,
            CliTool::SelectEllipse => Self::SelectEllipse,
            CliTool::SelectLasso => Self::SelectLasso,
            CliTool::SelectPolyLasso => Self::SelectPolyLasso,
            CliTool::SelectMagneticLasso => Self::SelectMagneticLasso,
            CliTool::SelectMagicWand => Self::SelectMagicWand,
            CliTool::Crop => Self::Crop,
            CliTool::Brush => Self::Brush,
            CliTool::Eraser => Self::Eraser,
            CliTool::PaintBucket => Self::PaintBucket,
            CliTool::Gradient => Self::Gradient,
            CliTool::Liquify => Self::Liquify,
            CliTool::Eyedropper => Self::Eyedropper,
            CliTool::Text => Self::Text,
            CliTool::Shape => Self::Shape,
            CliTool::Pen => Self::Pen,
            CliTool::PathSelect => Self::PathSelect,
        }
    }
}

fn parse_align_kind(raw: &str) -> Option<AlignKind> {
    match raw.to_ascii_lowercase().as_str() {
        "left" => Some(AlignKind::Left),
        "center-x" | "center-h" => Some(AlignKind::CenterX),
        "right" => Some(AlignKind::Right),
        "top" => Some(AlignKind::Top),
        "center-y" | "center-v" => Some(AlignKind::CenterY),
        "bottom" => Some(AlignKind::Bottom),
        _ => None,
    }
}

fn parse_distribute_kind(raw: &str) -> Option<DistributeKind> {
    match raw.to_ascii_lowercase().as_str() {
        "left" => Some(DistributeKind::Left),
        "center-x" | "center-h" => Some(DistributeKind::CenterX),
        "right" => Some(DistributeKind::Right),
        "top" => Some(DistributeKind::Top),
        "center-y" | "center-v" => Some(DistributeKind::CenterY),
        "bottom" => Some(DistributeKind::Bottom),
        _ => None,
    }
}

fn parse_object_align_reference(raw: &str, key_item: Option<u64>) -> Option<ObjectAlignReference> {
    match (raw.to_ascii_lowercase().as_str(), key_item) {
        ("auto", _) => Some(ObjectAlignReference::Auto),
        ("canvas", _) => Some(ObjectAlignReference::Canvas),
        ("selection", _) => Some(ObjectAlignReference::Selection),
        ("key-object" | "key_object" | "key", Some(id)) => Some(ObjectAlignReference::KeyObject {
            item_id: VectorItemId(id),
        }),
        _ => None,
    }
}

fn parse_quick_transform(raw: &str) -> Result<QuickTransformKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rotate_90_cw" | "rotate-90-cw" | "90cw" | "cw" => Ok(QuickTransformKind::Rotate90Cw),
        "rotate_90_ccw" | "rotate-90-ccw" | "90ccw" | "ccw" => Ok(QuickTransformKind::Rotate90Ccw),
        "rotate_180" | "rotate-180" | "180" => Ok(QuickTransformKind::Rotate180),
        "flip_horizontal" | "flip-horizontal" | "flip-h" | "fliph" => {
            Ok(QuickTransformKind::FlipHorizontal)
        }
        "flip_vertical" | "flip-vertical" | "flip-v" | "flipv" => {
            Ok(QuickTransformKind::FlipVertical)
        }
        _ => Err(format!(
            "invalid transform kind '{raw}': expected rotate-90-cw, rotate-90-ccw, rotate-180, flip-h, or flip-v"
        )),
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliBlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}

impl From<CliBlendMode> for BlendMode {
    fn from(v: CliBlendMode) -> Self {
        match v {
            CliBlendMode::Normal => Self::Normal,
            CliBlendMode::Multiply => Self::Multiply,
            CliBlendMode::Screen => Self::Screen,
            CliBlendMode::Overlay => Self::Overlay,
            CliBlendMode::Darken => Self::Darken,
            CliBlendMode::Lighten => Self::Lighten,
            CliBlendMode::Difference => Self::Difference,
        }
    }
}

fn parse_blend_mode(raw: &str) -> Result<BlendMode, String> {
    CliBlendMode::from_str(raw.trim(), true)
        .map(BlendMode::from)
        .map_err(|_| {
            format!(
                "invalid blend mode '{raw}': expected normal, multiply, screen, overlay, darken, lighten, or difference"
            )
        })
}

fn parse_mask_mode(raw: &str) -> Result<LayerMaskMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "reveal_all" | "reveal-all" => Ok(LayerMaskMode::RevealAll),
        "hide_all" | "hide-all" => Ok(LayerMaskMode::HideAll),
        "reveal_selection" | "reveal-selection" => Ok(LayerMaskMode::RevealSelection),
        "hide_selection" | "hide-selection" => Ok(LayerMaskMode::HideSelection),
        _ => Err(format!(
            "invalid mask mode '{raw}': expected reveal_all, hide_all, reveal_selection, or hide_selection"
        )),
    }
}

fn parse_edit_target(raw: &str) -> Result<LayerEditTarget, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pixels" => Ok(LayerEditTarget::Pixels),
        "mask" => Ok(LayerEditTarget::Mask),
        _ => Err(format!(
            "invalid edit target '{raw}': expected pixels or mask"
        )),
    }
}

fn parse_selection_mode(raw: &str) -> Result<SelectionMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "replace" => Ok(SelectionMode::Replace),
        "add" => Ok(SelectionMode::Add),
        "subtract" => Ok(SelectionMode::Subtract),
        "intersect" => Ok(SelectionMode::Intersect),
        _ => Err(format!(
            "invalid selection mode '{raw}': expected replace, add, subtract, or intersect"
        )),
    }
}

fn parse_brush_kind(raw: &str) -> Result<BrushKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "brush" => Ok(BrushKind::Brush),
        "eraser" => Ok(BrushKind::Eraser),
        _ => Err(format!(
            "invalid brush kind '{raw}': expected brush or eraser"
        )),
    }
}

fn parse_hex_rgba(raw: &str) -> Result<[u8; 4], String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.is_ascii() || (hex.len() != 6 && hex.len() != 8) {
        return Err(format!(
            "invalid color '{raw}': expected #RRGGBB or #RRGGBBAA"
        ));
    }
    let parse_byte = |s: &str| {
        u8::from_str_radix(s, 16)
            .map_err(|_| format!("invalid color '{raw}': expected #RRGGBB or #RRGGBBAA"))
    };
    let r = parse_byte(&hex[0..2])?;
    let g = parse_byte(&hex[2..4])?;
    let b = parse_byte(&hex[4..6])?;
    let a = if hex.len() == 8 {
        parse_byte(&hex[6..8])?
    } else {
        255
    };
    Ok([r, g, b, a])
}

fn parse_resample(raw: &str) -> Result<EditorResample, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "nearest" => Ok(EditorResample::Nearest),
        "bilinear" | "triangle" => Ok(EditorResample::Bilinear),
        "bicubic" | "catmull_rom" | "catmull-rom" => Ok(EditorResample::Bicubic),
        "gaussian" => Ok(EditorResample::Gaussian),
        "lanczos" | "lanczos3" => Ok(EditorResample::Lanczos),
        _ => Err(format!(
            "invalid resample '{raw}': expected nearest, bilinear, bicubic, gaussian, or lanczos"
        )),
    }
}

fn parse_canvas_background(raw: &str) -> Result<Option<[u8; 3]>, String> {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "transparent" => Ok(None),
        "white" => Ok(Some([255, 255, 255])),
        "black" => Ok(Some([0, 0, 0])),
        _ => {
            let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
            if hex.len() != 6 {
                return Err(format!(
                    "invalid background '{raw}': expected transparent, white, black, or #RRGGBB"
                ));
            }
            let [r, g, b, _] = parse_hex_rgba(trimmed)?;
            Ok(Some([r, g, b]))
        }
    }
}

fn parse_pad_color(raw: &str) -> Result<[u8; 4], String> {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "transparent" => Ok([0, 0, 0, 0]),
        "white" => Ok([255, 255, 255, 255]),
        "black" => Ok([0, 0, 0, 255]),
        _ => parse_hex_rgba(trimmed),
    }
}

fn parse_brush_points(raw: &[String]) -> Result<Vec<[f32; 2]>, String> {
    if raw.is_empty() {
        return Err("invalid points: at least one x,y point is required".to_owned());
    }
    let mut points = Vec::with_capacity(raw.len());
    for entry in raw {
        let trimmed = entry.trim();
        let Some((xs, ys)) = trimmed.split_once(',') else {
            return Err(format!("invalid point '{entry}': expected x,y"));
        };
        if ys.contains(',') {
            return Err(format!("invalid point '{entry}': expected x,y"));
        }
        let x: f32 = xs
            .trim()
            .parse()
            .map_err(|_| format!("invalid point '{entry}': expected finite x,y numbers"))?;
        let y: f32 = ys
            .trim()
            .parse()
            .map_err(|_| format!("invalid point '{entry}': expected finite x,y numbers"))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(format!(
                "invalid point '{entry}': expected finite x,y numbers"
            ));
        }
        points.push([x, y]);
    }
    Ok(points)
}

#[derive(Debug, Subcommand)]
enum JournalSub {
    Export {
        #[arg(long)]
        output: Option<PathBuf>,
    },
    Replay {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        stop_on_error: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigSub {
    Path,
    Show {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    Init {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    Validate {
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliResizeUnit {
    Px,
    Pt,
}

#[derive(Debug, Subcommand)]
enum DebugSub {
    Screenshot {
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        min_revision: Option<u64>,
        #[arg(long)]
        min_generation: Option<u64>,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    UiTree {
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    UiAction {
        #[arg(long)]
        target: String,
        #[arg(long, default_value = "click")]
        action: String,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    Resize {
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum, default_value_t = CliResizeUnit::Px)]
        unit: CliResizeUnit,
        #[arg(long, default_value_t = true, action = ArgAction::Set)]
        unmaximize: bool,
        #[arg(long)]
        allow_below_min: bool,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    WakeUp {
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    Restore {
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    Unmaximize {
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
}

#[derive(Debug, Subcommand)]
enum SubCmd {
    Status,
    Diagnostics,
    Query {
        #[arg(value_enum)]
        target: QueryTarget,
    },
    NewDoc {
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
    },
    CloseDoc {
        doc_id: u64,
    },
    SelectDoc {
        doc_id: u64,
    },
    RenameDoc {
        title: String,
        #[arg(long)]
        doc_id: Option<u64>,
    },
    RenameFile {
        new_file_name: String,
        #[arg(long)]
        doc_id: Option<u64>,
    },
    Open {
        path: String,
    },
    ImportLayer {
        path: String,
    },
    Save {
        #[arg(long)]
        path: Option<String>,
    },
    Export {
        path: String,
        #[arg(long)]
        confirm_flatten: bool,
        #[arg(long)]
        quality: Option<u8>,
    },
    AddLayer {
        #[arg(long)]
        name: Option<String>,
    },
    AddLayerOptions {
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "normal")]
        blend: String,
        #[arg(long, default_value_t = 1.0)]
        opacity: f32,
        #[arg(long)]
        clipped: bool,
    },
    DeleteLayer {
        layer_id: u64,
    },
    DuplicateLayer {
        layer_id: u64,
    },
    RenameLayer {
        layer_id: u64,
        name: String,
    },
    ReorderLayer {
        layer_id: u64,
        new_index: usize,
    },
    SelectLayers {
        layer_ids: Vec<u64>,
        #[arg(long)]
        active: Option<u64>,
    },
    SetVisibility {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        visible: bool,
    },
    SetLocked {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        locked: bool,
    },
    SetAlphaLock {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        alpha_lock: bool,
    },
    SetOpacity {
        layer_id: u64,
        opacity: f32,
        #[arg(long)]
        gesture_id: Option<String>,
    },
    SetBlendMode {
        layer_id: u64,
        #[arg(value_enum)]
        blend_mode: CliBlendMode,
    },
    MoveLayer {
        layer_id: u64,
        #[arg(allow_hyphen_values = true)]
        offset_x: i32,
        #[arg(allow_hyphen_values = true)]
        offset_y: i32,
        #[arg(long)]
        gesture_id: Option<String>,
    },
    AddMask {
        layer_id: u64,
        #[arg(long, default_value = "reveal_all")]
        mode: String,
    },
    RemoveMask {
        layer_id: u64,
    },
    ApplyMask {
        layer_id: u64,
    },
    InvertMask {
        layer_id: u64,
    },
    SetMaskEnabled {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        enabled: bool,
    },
    SetMaskLinked {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        linked: bool,
    },
    MoveMask {
        layer_id: u64,
        #[arg(allow_hyphen_values = true)]
        x: i32,
        #[arg(allow_hyphen_values = true)]
        y: i32,
        #[arg(long)]
        gesture_id: Option<String>,
    },
    SetEditTarget {
        layer_id: u64,
        target: String,
    },
    LoadSelectionFromLayer {
        layer_id: u64,
        #[arg(long, default_value = "replace")]
        mode: String,
    },
    LoadSelectionFromMask {
        layer_id: u64,
        #[arg(long, default_value = "replace")]
        mode: String,
    },
    TransferMask {
        from_layer_id: u64,
        to_layer_id: u64,
        #[arg(long)]
        copy: bool,
    },
    SoloVisibility {
        layer_id: u64,
    },
    SetClipped {
        layer_id: u64,
        #[arg(action = ArgAction::Set)]
        clipped: bool,
    },
    SetTool {
        #[arg(value_enum)]
        tool: CliTool,
    },
    CropCanvas {
        #[arg(allow_hyphen_values = true)]
        x0: i32,
        #[arg(allow_hyphen_values = true)]
        y0: i32,
        #[arg(allow_hyphen_values = true)]
        x1: i32,
        #[arg(allow_hyphen_values = true)]
        y1: i32,
    },
    ResizeCanvas {
        width: u32,
        height: u32,
        #[arg(long, default_value_t = 0.0)]
        anchor_x: f32,
        #[arg(long, default_value_t = 0.0)]
        anchor_y: f32,
        #[arg(long)]
        background: Option<String>,
    },
    ResizeImage {
        width: u32,
        height: u32,
        #[arg(long, default_value = "bicubic")]
        resample: String,
        #[arg(long)]
        pad_color: Option<String>,
    },
    BrushStroke {
        /// Stroke points as `x,y` pairs (at least 1 point), e.g. `--points 10,10 120,80`
        #[arg(long, num_args = 1.., value_delimiter = ' ')]
        points: Vec<String>,
        #[arg(long, default_value = "brush")]
        kind: String,
        #[arg(long, default_value_t = 24.0)]
        size: f32,
        #[arg(long, default_value_t = 0.8)]
        hardness: f32,
        #[arg(long, default_value_t = 1.0)]
        opacity: f32,
        #[arg(long, default_value_t = 1.0)]
        flow: f32,
        #[arg(long, default_value_t = 0.15)]
        spacing: f32,
        #[arg(long, default_value = "#FFFFFF")]
        color: String,
    },
    AddVectorLayer {
        #[arg(long)]
        name: Option<String>,
    },
    RasterizeLayer {
        layer_id: u64,
    },
    QuickTransform {
        /// Kind: rotate-90-cw | rotate-90-ccw | rotate-180 | flip-h | flip-v
        kind: String,
        #[arg(long)]
        selection_only: bool,
    },
    RotateImage {
        /// Kind: rotate-90-cw | rotate-90-ccw | rotate-180 | flip-h | flip-v
        kind: String,
    },
    AffineTransform {
        /// 6 comma-separated affine entries a,b,c,d,tx,ty
        #[arg(long, allow_hyphen_values = true)]
        matrix: String,
        #[arg(long, default_value = "bicubic")]
        resample: String,
        #[arg(long)]
        selection_only: bool,
    },
    AddTextLayer {
        text: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 32.0)]
        x: f32,
        #[arg(long, default_value_t = 64.0)]
        y: f32,
        #[arg(long, default_value_t = 48.0)]
        size: f32,
        #[arg(long, default_value = "#FFFFFF")]
        color: String,
        #[arg(long)]
        bold: bool,
        #[arg(long)]
        italic: bool,
    },
    AddAdjustmentLayer {
        /// Kind: invert | desaturate | brightness-contrast | hue-saturation | levels | curves | threshold | posterize
        kind: String,
        #[arg(long)]
        name: Option<String>,
    },
    Auto {
        /// Kind: tone | contrast | color
        kind: String,
    },
    Adjust {
        /// Kind: invert | desaturate | brightness-contrast | hue-saturation | exposure | threshold | posterize
        kind: String,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        brightness: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        contrast: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        hue: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        saturation: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        lightness: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        exposure: f32,
        #[arg(long, default_value_t = 128)]
        level: u8,
        #[arg(long, default_value_t = 4)]
        levels: u8,
    },
    Filter {
        /// Kind: gaussian-blur | box-blur | motion-blur | unsharp-mask | sharpen | high-pass | add-noise | median | mosaic | vignette
        kind: String,
        #[arg(long, default_value_t = 3.0)]
        radius: f32,
        #[arg(long, default_value_t = 50.0, allow_hyphen_values = true)]
        amount: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        angle: f32,
        #[arg(long, default_value_t = 12.0)]
        distance: f32,
        #[arg(long, default_value_t = 8)]
        cell_size: u32,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    AddVectorItem {
        /// Path to a JSON file containing a VectorItem
        #[arg(long)]
        json: String,
        #[arg(long)]
        layer: Option<u64>,
    },
    ObjectAlign {
        /// Kind: left | center-x | right | top | center-y | bottom
        kind: String,
        #[arg(long, default_value = "auto")]
        to: String,
        #[arg(long)]
        layer: u64,
        #[arg(long)]
        items: Vec<u64>,
        #[arg(long)]
        key_item: Option<u64>,
    },
    ObjectDistribute {
        /// Kind: left | center-x | right | top | center-y | bottom | spacing-h | spacing-v
        kind: String,
        #[arg(long, allow_hyphen_values = true)]
        gap: Option<i32>,
        #[arg(long)]
        layer: u64,
        #[arg(long)]
        items: Vec<u64>,
    },
    Align {
        /// Kind: left | center-x | right | top | center-y | bottom
        kind: String,
        #[arg(long, default_value = "auto")]
        to: String,
        #[arg(long)]
        layers: Vec<u64>,
    },
    Distribute {
        /// Kind: left | center-x | right | top | center-y | bottom | spacing-h | spacing-v
        kind: String,
        #[arg(long, allow_hyphen_values = true)]
        gap: Option<i32>,
        #[arg(long)]
        layers: Vec<u64>,
    },
    Undo,
    Redo,
    JumpHistory {
        index: usize,
    },
    ToggleRulers,
    ToggleGuides,
    ToggleGrid,
    Focus,
    Config {
        #[command(subcommand)]
        sub: ConfigSub,
    },
    Debug {
        #[command(subcommand)]
        sub: DebugSub,
    },
    Journal {
        #[command(subcommand)]
        sub: Option<JournalSub>,
    },
    RunScenario {
        file: PathBuf,
    },
    Shutdown,
}

fn editor_branding() -> AppBranding {
    AppBranding::simple(
        EDITOR_APP_SLUG,
        EDITOR_APP_ID_BASE,
        EDITOR_DISPLAY_NAME,
        EDITOR_ENV_PREFIX,
    )
}

fn resolve_paths(cli: &Cli) -> Result<AppPaths, String> {
    resolve_app_identity(
        editor_branding(),
        cli.profile.as_deref(),
        cli.sandbox_dir.clone(),
        Some(&cli.instance),
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
    )
    .map(|(_, paths)| paths)
}

fn resolve_config_path(paths: &AppPaths, explicit: Option<&Path>) -> PathBuf {
    resolve_app_config_path(paths, EDITOR_ENV_PREFIX, explicit)
}

fn send_ipc(
    rt: &tokio::runtime::Runtime,
    socket: &Path,
    timeout: Duration,
    req: &IpcRequest<EditorCommand, EditorQuery>,
) -> Result<IpcResponse<EditorEvent>, String> {
    rt.block_on(send_once_timeout(
        socket,
        req,
        Duration::from_secs(2),
        timeout,
    ))
}

fn dispatch_command(
    rt: &tokio::runtime::Runtime,
    socket: &Path,
    timeout: Duration,
    expected_revision: Option<u64>,
    idempotency_key: Option<String>,
    pretty: bool,
    cmd: EditorCommand,
) -> ExitCode {
    let mut env = Envelope::new(next_req_id("cli"), ClientKind::Cli, cmd);
    env.expected_revision = expected_revision;
    env.idempotency_key = idempotency_key;
    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Dispatch { envelope: env };
    match send_ipc(rt, socket, timeout, &req) {
        Ok(resp) => {
            let _ = print_ipc_response(&resp, pretty);
            match resp {
                IpcResponse::Command { response } if response.ok => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            }
        }
        Err(err) => {
            print_json(&json!({ "ok": false, "error": err }), pretty);
            ExitCode::FAILURE
        }
    }
}

fn handle_config_sub(paths: &AppPaths, sub: ConfigSub, pretty: bool) -> ExitCode {
    match sub {
        ConfigSub::Path => {
            let p = resolve_config_path(paths, None);
            print_json(&json!({ "path": p.to_string_lossy() }), pretty);
            ExitCode::SUCCESS
        }
        ConfigSub::Show { file } => {
            let p = resolve_config_path(paths, file.as_deref());
            let (cfg, _) = load_json_or_recover(
                &p,
                "editor_config",
                |loaded: EditorConfig| (loaded.sanitized(), false),
                EditorConfig::default,
            );
            print_json(
                &json!({ "path": p.to_string_lossy(), "config": cfg }),
                pretty,
            );
            ExitCode::SUCCESS
        }
        ConfigSub::Init { file, force } => {
            let p = resolve_config_path(paths, file.as_deref());
            if p.exists() && !force {
                print_json(
                    &json!({ "ok": false, "error": format!("config already exists at {}", p.display()) }),
                    pretty,
                );
                return ExitCode::FAILURE;
            }
            let cfg = EditorConfig::default();
            match write_json_atomically(&cfg, &p) {
                Ok(()) => {
                    print_json(&json!({ "ok": true, "path": p.to_string_lossy() }), pretty);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        ConfigSub::Validate { file } => {
            let p = resolve_config_path(paths, file.as_deref());
            let Ok(raw) = std::fs::read_to_string(&p) else {
                print_json(
                    &json!({ "ok": false, "error": format!("cannot read {}", p.display()) }),
                    pretty,
                );
                return ExitCode::FAILURE;
            };
            match serde_json::from_str::<EditorConfig>(&raw) {
                Ok(parsed) => {
                    let clean = parsed.clone().sanitized();
                    print_json(
                        &json!({
                            "ok": true,
                            "path": p.to_string_lossy(),
                            "sanitized_changed": clean != parsed,
                        }),
                        pretty,
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn handle_debug_sub(
    rt: &tokio::runtime::Runtime,
    socket: &Path,
    timeout: Duration,
    sub: DebugSub,
    pretty: bool,
) -> ExitCode {
    let (debug_req, output_path) = match sub {
        DebugSub::Screenshot {
            output,
            min_revision,
            min_generation,
            timeout_ms,
        } => (
            DebugRequest::Screenshot(ScreenshotRequest {
                request_id: next_req_id("shot"),
                target_window: None,
                min_revision,
                min_generation,
                timeout_ms: timeout_ms.unwrap_or(4000),
            }),
            output,
        ),
        DebugSub::UiTree { timeout_ms } => (
            DebugRequest::UiTree {
                timeout_ms: timeout_ms.unwrap_or(3000),
            },
            None,
        ),
        DebugSub::UiAction {
            target,
            action,
            timeout_ms,
        } => (
            DebugRequest::GuiAction(GuiActionRequest {
                request_id: next_req_id("act"),
                target_id: target,
                action,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::Resize {
            width,
            height,
            unit,
            unmaximize,
            allow_below_min,
            timeout_ms,
        } => (
            DebugRequest::ResizeWindow(WindowResizeRequest {
                request_id: next_req_id("resize"),
                width,
                height,
                unit: match unit {
                    CliResizeUnit::Px => ResizeUnit::Px,
                    CliResizeUnit::Pt => ResizeUnit::Pt,
                },
                unmaximize,
                allow_below_min,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::WakeUp { token, timeout_ms } => (
            DebugRequest::WindowControl(WindowControlRequest {
                request_id: next_req_id("wake"),
                action: WindowControlAction::WakeUp,
                activation_token: token,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::Restore { timeout_ms } => (
            DebugRequest::WindowControl(WindowControlRequest {
                request_id: next_req_id("restore"),
                action: WindowControlAction::Restore,
                activation_token: None,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
        DebugSub::Unmaximize { timeout_ms } => (
            DebugRequest::WindowControl(WindowControlRequest {
                request_id: next_req_id("unmax"),
                action: WindowControlAction::Unmaximize,
                activation_token: None,
                timeout_ms: timeout_ms.unwrap_or(3000),
            }),
            None,
        ),
    };
    let req: IpcRequest<EditorCommand, EditorQuery> = IpcRequest::Debug { request: debug_req };
    match send_ipc(rt, socket, timeout, &req) {
        Ok(IpcResponse::Debug {
            response: DebugResponse::Screenshot(art),
        }) => {
            if let Some(out) = output_path
                && let Ok(bytes) = std::fs::read(&art.artifact_path)
                && let Err(err) = write_bytes_atomically(&bytes, &out)
            {
                print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                return ExitCode::FAILURE;
            }
            print_json(
                &json!({
                    "ok": true,
                    "width": art.width,
                    "height": art.height,
                    "rendered_revision": art.rendered_revision,
                    "rendered_generation": art.rendered_generation,
                    "artifact_path": art.artifact_path,
                    "byte_len": art.byte_len,
                }),
                pretty,
            );
            ExitCode::SUCCESS
        }
        Ok(resp) => {
            let _ = print_ipc_response(&resp, pretty);
            if matches!(resp, IpcResponse::Error { .. }) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            print_json(&json!({ "ok": false, "error": err }), pretty);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let pretty = cli.pretty;
    let paths = match resolve_paths(&cli) {
        Ok(p) => p,
        Err(err) => {
            print_json(&json!({ "ok": false, "error": err }), pretty);
            return ExitCode::FAILURE;
        }
    };

    if let SubCmd::Config { sub } = cli.command {
        return handle_config_sub(&paths, sub, pretty);
    }

    if let SubCmd::Query {
        target: QueryTarget::SupportedFormats,
    } = cli.command
    {
        print_json(
            &json!({
                "extensions": all_supported_extensions(),
                "open_extensions": editor_open_extensions(),
                "export_extensions": editor_export_extensions(),
                "count": SUPPORTED_IMAGE_SPECS.len(),
                "native_project": ["ora"],
                "layered_import": ["ora", "psd"],
            }),
            cli.pretty,
        );
        return ExitCode::SUCCESS;
    }

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            print_json(
                &json!({ "ok": false, "error": err.to_string() }),
                cli.pretty,
            );
            return ExitCode::FAILURE;
        }
    };

    let socket = paths.socket_path.clone();
    let timeout = Duration::from_millis(cli.timeout_ms);
    let expected_revision = cli.expected_revision;
    let idempotency_key = cli.idempotency_key.clone();
    let pretty = cli.pretty;
    let dispatch = |cmd: EditorCommand| {
        dispatch_command(
            &rt,
            &socket,
            timeout,
            expected_revision,
            idempotency_key.clone(),
            pretty,
            cmd,
        )
    };

    match cli.command {
        SubCmd::Config { .. } => unreachable!(),
        SubCmd::Status => match send_ipc(&rt, &socket, timeout, &IpcRequest::Status) {
            Ok(resp) => {
                let _ = print_ipc_response(&resp, cli.pretty);
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::Diagnostics => match send_ipc(
            &rt,
            &socket,
            timeout,
            &IpcRequest::Debug {
                request: DebugRequest::Inspect,
            },
        ) {
            Ok(resp) => {
                let _ = print_ipc_response(&resp, cli.pretty);
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::Query { target } => {
            let query = match target {
                QueryTarget::State => EditorQuery::State,
                QueryTarget::NormalizedState => EditorQuery::NormalizedState,
                QueryTarget::Schema => EditorQuery::Schema,
                QueryTarget::Config => EditorQuery::Config,
                QueryTarget::Diagnostics => EditorQuery::Diagnostics,
                QueryTarget::SupportedFormats => EditorQuery::SupportedFormats,
            };
            match send_ipc(&rt, &socket, timeout, &IpcRequest::Query { query }) {
                Ok(resp) => {
                    let _ = print_ipc_response(&resp, cli.pretty);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::NewDoc {
            title,
            width,
            height,
        } => dispatch(EditorCommand::NewDocument {
            title,
            width,
            height,
        }),
        SubCmd::CloseDoc { doc_id } => dispatch(EditorCommand::CloseDocument {
            doc_id: DocumentId(doc_id),
        }),
        SubCmd::SelectDoc { doc_id } => dispatch(EditorCommand::SelectDocument {
            doc_id: DocumentId(doc_id),
        }),
        SubCmd::RenameDoc { title, doc_id } => dispatch(EditorCommand::RenameDocument {
            doc_id: doc_id.map(DocumentId),
            title,
        }),
        SubCmd::RenameFile {
            new_file_name,
            doc_id,
        } => dispatch(EditorCommand::RenameDocumentFile {
            doc_id: doc_id.map(DocumentId),
            new_file_name,
        }),
        SubCmd::Open { path } => dispatch(EditorCommand::OpenFile { path }),
        SubCmd::ImportLayer { path } => dispatch(EditorCommand::ImportLayer { path }),
        SubCmd::Save { path } => dispatch(EditorCommand::SaveDocument { path }),
        SubCmd::Export {
            path,
            confirm_flatten,
            quality,
        } => dispatch(EditorCommand::ExportDocument {
            path,
            confirm_flatten,
            quality,
        }),
        SubCmd::AddLayer { name } => dispatch(EditorCommand::AddEmptyLayer { name }),
        SubCmd::AddLayerOptions {
            name,
            blend,
            opacity,
            clipped,
        } => match parse_blend_mode(&blend) {
            Ok(blend_mode) => dispatch(EditorCommand::AddLayerWithOptions {
                name,
                blend_mode,
                opacity,
                clipped_to_below: clipped,
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::DeleteLayer { layer_id } => dispatch(EditorCommand::DeleteLayer {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::DuplicateLayer { layer_id } => dispatch(EditorCommand::DuplicateLayer {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::RenameLayer { layer_id, name } => dispatch(EditorCommand::RenameLayer {
            layer_id: LayerId(layer_id),
            name,
        }),
        SubCmd::ReorderLayer {
            layer_id,
            new_index,
        } => dispatch(EditorCommand::ReorderLayer {
            layer_id: LayerId(layer_id),
            new_index,
        }),
        SubCmd::SelectLayers { layer_ids, active } => dispatch(EditorCommand::SelectLayers {
            layer_ids: layer_ids.into_iter().map(LayerId).collect(),
            active_layer_id: active.map(LayerId),
        }),
        SubCmd::SetVisibility { layer_id, visible } => {
            dispatch(EditorCommand::SetLayerVisibility {
                layer_id: LayerId(layer_id),
                visible,
            })
        }
        SubCmd::SetLocked { layer_id, locked } => dispatch(EditorCommand::SetLayerLocked {
            layer_id: LayerId(layer_id),
            locked,
        }),
        SubCmd::SetAlphaLock {
            layer_id,
            alpha_lock,
        } => dispatch(EditorCommand::SetLayerAlphaLock {
            layer_id: LayerId(layer_id),
            alpha_lock,
        }),
        SubCmd::SetOpacity {
            layer_id,
            opacity,
            gesture_id,
        } => dispatch(EditorCommand::SetLayerOpacity {
            layer_id: LayerId(layer_id),
            opacity,
            gesture_id,
        }),
        SubCmd::SetBlendMode {
            layer_id,
            blend_mode,
        } => dispatch(EditorCommand::SetLayerBlendMode {
            layer_id: LayerId(layer_id),
            blend_mode: blend_mode.into(),
        }),
        SubCmd::MoveLayer {
            layer_id,
            offset_x,
            offset_y,
            gesture_id,
        } => dispatch(EditorCommand::MoveLayer {
            layer_id: LayerId(layer_id),
            offset_x,
            offset_y,
            gesture_id,
        }),
        SubCmd::AddMask { layer_id, mode } => match parse_mask_mode(&mode) {
            Ok(mode) => dispatch(EditorCommand::AddLayerMask {
                layer_id: LayerId(layer_id),
                mode,
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::RemoveMask { layer_id } => dispatch(EditorCommand::RemoveLayerMask {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::ApplyMask { layer_id } => dispatch(EditorCommand::ApplyLayerMask {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::InvertMask { layer_id } => dispatch(EditorCommand::InvertLayerMask {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::SetMaskEnabled { layer_id, enabled } => {
            dispatch(EditorCommand::SetLayerMaskEnabled {
                layer_id: LayerId(layer_id),
                enabled,
            })
        }
        SubCmd::SetMaskLinked { layer_id, linked } => dispatch(EditorCommand::SetLayerMaskLinked {
            layer_id: LayerId(layer_id),
            linked,
        }),
        SubCmd::MoveMask {
            layer_id,
            x,
            y,
            gesture_id,
        } => dispatch(EditorCommand::MoveLayerMask {
            layer_id: LayerId(layer_id),
            offset_x: x,
            offset_y: y,
            gesture_id,
        }),
        SubCmd::SetEditTarget { layer_id, target } => match parse_edit_target(&target) {
            Ok(target) => dispatch(EditorCommand::SetLayerEditTarget {
                layer_id: LayerId(layer_id),
                target,
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::LoadSelectionFromLayer { layer_id, mode } => match parse_selection_mode(&mode) {
            Ok(mode) => dispatch(EditorCommand::LoadSelectionFromLayer {
                layer_id: LayerId(layer_id),
                mode,
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::LoadSelectionFromMask { layer_id, mode } => match parse_selection_mode(&mode) {
            Ok(mode) => dispatch(EditorCommand::LoadSelectionFromMask {
                layer_id: LayerId(layer_id),
                mode,
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::TransferMask {
            from_layer_id,
            to_layer_id,
            copy,
        } => dispatch(EditorCommand::TransferLayerMask {
            from_layer_id: LayerId(from_layer_id),
            to_layer_id: LayerId(to_layer_id),
            copy,
        }),
        SubCmd::SoloVisibility { layer_id } => dispatch(EditorCommand::SoloLayerVisibility {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::SetClipped { layer_id, clipped } => dispatch(EditorCommand::SetLayerClipped {
            layer_id: LayerId(layer_id),
            clipped,
        }),
        SubCmd::SetTool { tool } => dispatch(EditorCommand::SetActiveTool { tool: tool.into() }),
        SubCmd::CropCanvas { x0, y0, x1, y1 } => dispatch(EditorCommand::CropCanvas {
            rect: [x0, y0, x1, y1],
        }),
        SubCmd::ResizeCanvas {
            width,
            height,
            anchor_x,
            anchor_y,
            background,
        } => {
            let parsed_bg = match background {
                Some(raw) => match parse_canvas_background(&raw) {
                    Ok(bg) => Some(bg),
                    Err(err) => {
                        print_json(&json!({ "ok": false, "error": err }), pretty);
                        return ExitCode::FAILURE;
                    }
                },
                None => None,
            };
            dispatch(EditorCommand::ResizeCanvas {
                width,
                height,
                anchor_x,
                anchor_y,
                background: parsed_bg,
            })
        }
        SubCmd::ResizeImage {
            width,
            height,
            resample,
            pad_color,
        } => {
            let parsed = (|| -> Result<EditorCommand, String> {
                let resample = parse_resample(&resample)?;
                let pad_rgba = pad_color.as_deref().map(parse_pad_color).transpose()?;
                Ok(EditorCommand::ResizeImage {
                    width,
                    height,
                    resample,
                    pad_rgba,
                })
            })();
            match parsed {
                Ok(cmd) => dispatch(cmd),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::BrushStroke {
            points,
            kind,
            size,
            hardness,
            opacity,
            flow,
            spacing,
            color,
        } => {
            let parsed = (|| -> Result<EditorCommand, String> {
                let kind = parse_brush_kind(&kind)?;
                let rgba = parse_hex_rgba(&color)?;
                let points = parse_brush_points(&points)?;
                Ok(EditorCommand::ApplyBrushStroke {
                    params: BrushStrokeParams {
                        kind,
                        size_px: size,
                        hardness,
                        opacity,
                        flow,
                        spacing,
                        rgba,
                    },
                    points,
                })
            })();
            match parsed {
                Ok(cmd) => dispatch(cmd),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::AddVectorLayer { name } => dispatch(EditorCommand::AddVectorLayer { name }),
        SubCmd::RasterizeLayer { layer_id } => dispatch(EditorCommand::RasterizeLayer {
            layer_id: LayerId(layer_id),
        }),
        SubCmd::QuickTransform {
            kind,
            selection_only,
        } => match parse_quick_transform(&kind) {
            Ok(k) => dispatch(EditorCommand::QuickTransformLayer {
                kind: k,
                target: if selection_only {
                    TransformTargetKind::SelectionOnly
                } else {
                    TransformTargetKind::ActiveLayerOrSelection
                },
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::RotateImage { kind } => match parse_quick_transform(&kind) {
            Ok(k) => dispatch(EditorCommand::RotateImageDocument { kind: k }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::AffineTransform {
            matrix,
            resample,
            selection_only,
        } => {
            let parsed = (|| -> Result<EditorCommand, String> {
                let parts: Vec<f64> = matrix
                    .split(',')
                    .map(|s| {
                        s.trim()
                            .parse::<f64>()
                            .map_err(|_| format!("invalid matrix float '{s}'"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if parts.len() != 6 {
                    return Err(format!(
                        "expected 6 comma-separated floats for --matrix, got {}",
                        parts.len()
                    ));
                }
                let r = parse_resample(&resample)?;
                Ok(EditorCommand::CommitTransform {
                    spec: TransformSpec::Affine {
                        matrix: [parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]],
                    },
                    resample: r,
                    target: if selection_only {
                        TransformTargetKind::SelectionOnly
                    } else {
                        TransformTargetKind::ActiveLayerOrSelection
                    },
                })
            })();
            match parsed {
                Ok(cmd) => dispatch(cmd),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::AddTextLayer {
            text,
            name,
            x,
            y,
            size,
            color,
            bold,
            italic,
        } => match parse_hex_rgba(&color) {
            Ok(rgba) => dispatch(EditorCommand::AddTextLayer {
                name,
                spec: TextLayerSpec {
                    text,
                    x,
                    y,
                    font_size: size,
                    color: rgba,
                    align: TextAlign::Left,
                    bold,
                    italic,
                    line_height: 1.25,
                    letter_spacing: 0.0,
                    max_width: None,
                },
            }),
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), pretty);
                ExitCode::FAILURE
            }
        },
        SubCmd::AddAdjustmentLayer { kind, name } => {
            let spec = match kind.to_ascii_lowercase().as_str() {
                "invert" => Ok(AdjustmentSpec::Invert),
                "desaturate" => Ok(AdjustmentSpec::Desaturate),
                "brightness-contrast" | "bc" => Ok(AdjustmentSpec::BrightnessContrast {
                    brightness: 0.0,
                    contrast: 0.0,
                    use_legacy: false,
                }),
                "hue-saturation" | "hsv" | "hsl" => Ok(AdjustmentSpec::HueSaturation {
                    hue: 0.0,
                    saturation: 0.0,
                    lightness: 0.0,
                    colorize: false,
                }),
                "levels" => Ok(AdjustmentSpec::default_levels()),
                "curves" => Ok(AdjustmentSpec::default_curves()),
                "threshold" => Ok(AdjustmentSpec::Threshold { level: 128 }),
                "posterize" => Ok(AdjustmentSpec::Posterize { levels: 4 }),
                other => Err(format!("unknown adjustment layer kind '{other}'")),
            };
            match spec {
                Ok(s) => dispatch(EditorCommand::AddAdjustmentLayer { name, spec: s }),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::Auto { kind } => {
            let parsed = match kind.to_ascii_lowercase().as_str() {
                "tone" | "auto-tone" => Ok(AutoAdjustmentKind::AutoTone),
                "contrast" | "auto-contrast" => Ok(AutoAdjustmentKind::AutoContrast),
                "color" | "auto-color" => Ok(AutoAdjustmentKind::AutoColor),
                other => Err(format!("unknown auto adjustment '{other}'")),
            };
            match parsed {
                Ok(k) => dispatch(EditorCommand::ApplyAutoAdjustment { kind: k }),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::Adjust {
            kind,
            brightness,
            contrast,
            hue,
            saturation,
            lightness,
            exposure,
            level,
            levels,
        } => {
            let spec = match kind.to_ascii_lowercase().as_str() {
                "invert" => Ok(AdjustmentSpec::Invert),
                "desaturate" => Ok(AdjustmentSpec::Desaturate),
                "brightness-contrast" | "bc" => Ok(AdjustmentSpec::BrightnessContrast {
                    brightness,
                    contrast,
                    use_legacy: false,
                }),
                "hue-saturation" | "hsv" | "hsl" => Ok(AdjustmentSpec::HueSaturation {
                    hue,
                    saturation,
                    lightness,
                    colorize: false,
                }),
                "exposure" => Ok(AdjustmentSpec::Exposure {
                    exposure,
                    offset: 0.0,
                    gamma: 1.0,
                }),
                "threshold" => Ok(AdjustmentSpec::Threshold { level }),
                "posterize" => Ok(AdjustmentSpec::Posterize { levels }),
                other => Err(format!("unknown adjustment kind '{other}'")),
            };
            match spec {
                Ok(s) => dispatch(EditorCommand::ApplyColorAdjustment { spec: s }),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::Filter {
            kind,
            radius,
            amount,
            angle,
            distance,
            cell_size,
            seed,
        } => {
            let spec = match kind.to_ascii_lowercase().as_str() {
                "gaussian-blur" | "blur" => Ok(FilterSpec::GaussianBlur { radius }),
                "box-blur" => Ok(FilterSpec::BoxBlur {
                    radius: radius.round().max(1.0) as u32,
                }),
                "motion-blur" => Ok(FilterSpec::MotionBlur {
                    angle_deg: angle,
                    distance,
                }),
                "unsharp-mask" => Ok(FilterSpec::UnsharpMask {
                    amount,
                    radius,
                    threshold: 0,
                }),
                "sharpen" => Ok(FilterSpec::Sharpen {
                    strength: (amount / 100.0).max(0.1),
                }),
                "high-pass" => Ok(FilterSpec::HighPass { radius }),
                "add-noise" | "noise" => Ok(FilterSpec::AddNoise {
                    amount,
                    gaussian: true,
                    monochromatic: false,
                    seed,
                }),
                "median" => Ok(FilterSpec::Median {
                    radius: radius.round().max(1.0) as u32,
                }),
                "mosaic" => Ok(FilterSpec::Mosaic { cell_size }),
                "vignette" => Ok(FilterSpec::Vignette {
                    amount,
                    midpoint: 50.0,
                    feather: 50.0,
                }),
                other => Err(format!("unknown filter kind '{other}'")),
            };
            match spec {
                Ok(s) => dispatch(EditorCommand::ApplyFilter { spec: s }),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::AddVectorItem { json, layer } => {
            let raw = match std::fs::read_to_string(&json) {
                Ok(v) => v,
                Err(err) => {
                    print_json(
                        &json!({ "ok": false, "error": format!("cannot read {json}: {err}") }),
                        pretty,
                    );
                    return ExitCode::FAILURE;
                }
            };
            match serde_json::from_str::<VectorItem>(&raw) {
                Ok(item) => dispatch(EditorCommand::AddVectorItem {
                    layer_id: layer.map(LayerId),
                    item,
                    force_new_layer: false,
                }),
                Err(err) => {
                    print_json(
                        &json!({ "ok": false, "error": format!("invalid VectorItem JSON: {err}") }),
                        pretty,
                    );
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::ObjectAlign {
            kind,
            to,
            layer,
            items,
            key_item,
        } => {
            let parsed = parse_align_kind(&kind).zip(parse_object_align_reference(&to, key_item));
            match parsed {
                Some((k, r)) => dispatch(EditorCommand::AlignVectorItems {
                    layer_id: LayerId(layer),
                    item_ids: items.into_iter().map(VectorItemId).collect(),
                    kind: k,
                    reference: r,
                }),
                None => {
                    print_json(
                        &json!({ "ok": false, "error": "invalid align kind or reference" }),
                        pretty,
                    );
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::ObjectDistribute {
            kind,
            gap,
            layer,
            items,
        } => {
            let item_ids: Vec<VectorItemId> = items.into_iter().map(VectorItemId).collect();
            let cmd = match kind.to_ascii_lowercase().as_str() {
                "spacing-h" => Some(EditorCommand::DistributeVectorItemSpacing {
                    layer_id: LayerId(layer),
                    item_ids,
                    axis: AlignAxis::Horizontal,
                    gap_px: gap,
                }),
                "spacing-v" => Some(EditorCommand::DistributeVectorItemSpacing {
                    layer_id: LayerId(layer),
                    item_ids,
                    axis: AlignAxis::Vertical,
                    gap_px: gap,
                }),
                other => {
                    parse_distribute_kind(other).map(|k| EditorCommand::DistributeVectorItems {
                        layer_id: LayerId(layer),
                        item_ids,
                        kind: k,
                    })
                }
            };
            match cmd {
                Some(c) => dispatch(c),
                None => {
                    print_json(
                        &json!({ "ok": false, "error": "invalid distribute kind" }),
                        pretty,
                    );
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::Align { kind, to, layers } => {
            let parsed_kind = match kind.to_ascii_lowercase().as_str() {
                "left" => Ok(AlignKind::Left),
                "center-x" | "center-h" => Ok(AlignKind::CenterX),
                "right" => Ok(AlignKind::Right),
                "top" => Ok(AlignKind::Top),
                "center-y" | "center-v" => Ok(AlignKind::CenterY),
                "bottom" => Ok(AlignKind::Bottom),
                other => Err(format!("unknown align kind '{other}'")),
            };
            let parsed_ref = match to.to_ascii_lowercase().as_str() {
                "auto" => Ok(AlignReference::Auto),
                "canvas" => Ok(AlignReference::Canvas),
                "selection" => Ok(AlignReference::Selection),
                other => Err(format!("unknown align reference '{other}'")),
            };
            match (parsed_kind, parsed_ref) {
                (Ok(k), Ok(r)) => dispatch(EditorCommand::AlignLayers {
                    layer_ids: layers.into_iter().map(LayerId).collect(),
                    kind: k,
                    reference: r,
                }),
                (Err(err), _) | (_, Err(err)) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::Distribute { kind, gap, layers } => {
            let layer_ids: Vec<LayerId> = layers.into_iter().map(LayerId).collect();
            let cmd = match kind.to_ascii_lowercase().as_str() {
                "spacing-h" => Ok(EditorCommand::DistributeLayerSpacing {
                    layer_ids,
                    axis: AlignAxis::Horizontal,
                    gap_px: gap,
                    key_layer_id: None,
                }),
                "spacing-v" => Ok(EditorCommand::DistributeLayerSpacing {
                    layer_ids,
                    axis: AlignAxis::Vertical,
                    gap_px: gap,
                    key_layer_id: None,
                }),
                "left" => Ok(EditorCommand::DistributeLayers {
                    layer_ids,
                    kind: DistributeKind::Left,
                    reference: AlignReference::Auto,
                }),
                "center-x" | "center-h" => Ok(EditorCommand::DistributeLayers {
                    layer_ids,
                    kind: DistributeKind::CenterX,
                    reference: AlignReference::Auto,
                }),
                "right" => Ok(EditorCommand::DistributeLayers {
                    layer_ids,
                    kind: DistributeKind::Right,
                    reference: AlignReference::Auto,
                }),
                "top" => Ok(EditorCommand::DistributeLayers {
                    layer_ids,
                    kind: DistributeKind::Top,
                    reference: AlignReference::Auto,
                }),
                "center-y" | "center-v" => Ok(EditorCommand::DistributeLayers {
                    layer_ids,
                    kind: DistributeKind::CenterY,
                    reference: AlignReference::Auto,
                }),
                "bottom" => Ok(EditorCommand::DistributeLayers {
                    layer_ids,
                    kind: DistributeKind::Bottom,
                    reference: AlignReference::Auto,
                }),
                other => Err(format!("unknown distribute kind '{other}'")),
            };
            match cmd {
                Ok(c) => dispatch(c),
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    ExitCode::FAILURE
                }
            }
        }
        SubCmd::Undo => dispatch(EditorCommand::Undo),
        SubCmd::Redo => dispatch(EditorCommand::Redo),
        SubCmd::JumpHistory { index } => dispatch(EditorCommand::JumpHistory { index }),
        SubCmd::ToggleRulers => dispatch(EditorCommand::ToggleRulers),
        SubCmd::ToggleGuides => dispatch(EditorCommand::ToggleGuides),
        SubCmd::ToggleGrid => dispatch(EditorCommand::ToggleGrid),
        SubCmd::Focus => dispatch(EditorCommand::FocusWindow),
        SubCmd::Debug { sub } => handle_debug_sub(&rt, &socket, timeout, sub, pretty),
        SubCmd::Journal { sub } => match sub {
            None | Some(JournalSub::Export { output: None }) => {
                match send_ipc(&rt, &socket, timeout, &IpcRequest::JournalExport) {
                    Ok(resp) => {
                        let _ = print_ipc_response(&resp, pretty);
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        print_json(&json!({ "ok": false, "error": err }), pretty);
                        ExitCode::FAILURE
                    }
                }
            }
            Some(JournalSub::Export { output: Some(out) }) => {
                let lines: Vec<String> =
                    match send_ipc(&rt, &socket, timeout, &IpcRequest::JournalExport) {
                        Ok(IpcResponse::JournalRecords { records }) => records
                            .iter()
                            .filter_map(|v| serde_json::to_string(v).ok())
                            .collect(),
                        _ => {
                            let jf = paths.journal_file();
                            if !jf.is_file() {
                                Vec::new()
                            } else {
                                match std::fs::read_to_string(&jf) {
                                    Ok(raw) => raw
                                        .lines()
                                        .filter(|l| !l.trim().is_empty())
                                        .map(str::to_owned)
                                        .collect(),
                                    Err(err) => {
                                        print_json(
                                            &json!({ "ok": false, "error": err.to_string() }),
                                            pretty,
                                        );
                                        return ExitCode::FAILURE;
                                    }
                                }
                            }
                        }
                    };
                let mut payload = lines.join("\n");
                if !payload.is_empty() {
                    payload.push('\n');
                }
                if let Err(err) = write_bytes_atomically(payload.as_bytes(), &out) {
                    print_json(&json!({ "ok": false, "error": err.to_string() }), pretty);
                    return ExitCode::FAILURE;
                }
                print_json(
                    &json!({ "ok": true, "records": lines.len(), "output": out.to_string_lossy() }),
                    pretty,
                );
                ExitCode::SUCCESS
            }
            Some(JournalSub::Replay {
                input,
                stop_on_error,
            }) => {
                let exe = find_headless_binary();
                let mut cmd = std::process::Command::new(&exe);
                cmd.arg("--replay").arg(&input).arg("--quiet-stderr");
                if stop_on_error {
                    cmd.arg("--stop-on-error");
                }
                match cmd.output() {
                    Ok(out) => {
                        if let Ok(val) = serde_json::from_slice::<Value>(&out.stdout) {
                            print_json(&val, pretty);
                        } else {
                            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
                            print_json(&json!({ "ok": false, "error": stderr }), pretty);
                            return ExitCode::FAILURE;
                        }
                        if out.status.success() {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        }
                    }
                    Err(err) => {
                        print_json(
                            &json!({ "ok": false, "error": format!("cannot invoke {}: {err}", exe.display()) }),
                            pretty,
                        );
                        ExitCode::FAILURE
                    }
                }
            }
        },
        SubCmd::RunScenario { file } => {
            let Ok(raw) = std::fs::read_to_string(&file) else {
                print_json(
                    &json!({ "ok": false, "error": format!("cannot read scenario {}", file.display()) }),
                    pretty,
                );
                return ExitCode::FAILURE;
            };
            let scenario = match parse_scenario::<EditorCommand, EditorQuery>(&raw) {
                Ok(s) => s,
                Err(err) => {
                    print_json(&json!({ "ok": false, "error": err }), pretty);
                    return ExitCode::FAILURE;
                }
            };
            let report = rt.block_on(run_scenario_over_ipc::<
                EditorCommand,
                EditorQuery,
                EditorEvent,
            >(&socket, &scenario));
            print_json(
                &serde_json::to_value(&report).unwrap_or(Value::Null),
                pretty,
            );
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        SubCmd::Shutdown => match send_ipc(&rt, &socket, timeout, &IpcRequest::Quit) {
            Ok(resp) => {
                let _ = print_ipc_response(&resp, cli.pretty);
                ExitCode::SUCCESS
            }
            Err(err) => {
                print_json(&json!({ "ok": false, "error": err }), cli.pretty);
                ExitCode::FAILURE
            }
        },
    }
}

fn find_headless_binary() -> PathBuf {
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        for candidate in [
            "photon-image-editor-headless",
            "photon-image-editor-headless-dev",
        ] {
            let sibling = dir.join(candidate);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("photon-image-editor-headless")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mask_mode_variants() {
        assert_eq!(parse_mask_mode("reveal_all"), Ok(LayerMaskMode::RevealAll));
        assert_eq!(parse_mask_mode("reveal-all"), Ok(LayerMaskMode::RevealAll));
        assert_eq!(parse_mask_mode("hide_all"), Ok(LayerMaskMode::HideAll));
        assert_eq!(parse_mask_mode("hide-all"), Ok(LayerMaskMode::HideAll));
        assert_eq!(
            parse_mask_mode("reveal_selection"),
            Ok(LayerMaskMode::RevealSelection)
        );
        assert_eq!(
            parse_mask_mode("reveal-selection"),
            Ok(LayerMaskMode::RevealSelection)
        );
        assert_eq!(
            parse_mask_mode("hide_selection"),
            Ok(LayerMaskMode::HideSelection)
        );
        assert_eq!(
            parse_mask_mode("hide-selection"),
            Ok(LayerMaskMode::HideSelection)
        );
        assert!(parse_mask_mode("unknown").is_err());
    }

    #[test]
    fn parse_blend_edit_and_selection_modes() {
        assert_eq!(parse_blend_mode("normal"), Ok(BlendMode::Normal));
        assert_eq!(parse_blend_mode("Multiply"), Ok(BlendMode::Multiply));
        assert!(parse_blend_mode("invalid").is_err());

        assert_eq!(parse_edit_target("pixels"), Ok(LayerEditTarget::Pixels));
        assert_eq!(parse_edit_target("mask"), Ok(LayerEditTarget::Mask));
        assert!(parse_edit_target("alpha").is_err());

        assert_eq!(parse_selection_mode("replace"), Ok(SelectionMode::Replace));
        assert_eq!(parse_selection_mode("add"), Ok(SelectionMode::Add));
        assert_eq!(
            parse_selection_mode("subtract"),
            Ok(SelectionMode::Subtract)
        );
        assert_eq!(
            parse_selection_mode("intersect"),
            Ok(SelectionMode::Intersect)
        );
        assert!(parse_selection_mode("xor").is_err());
    }

    #[test]
    fn cli_parses_new_layer_and_mask_subcommands() {
        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "add-mask",
            "2",
            "--mode",
            "hide-selection",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            SubCmd::AddMask { layer_id: 2, ref mode } if mode == "hide-selection"
        ));

        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "add-layer-options",
            "--name",
            "Shade",
            "--blend",
            "multiply",
            "--opacity",
            "0.5",
            "--clipped",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            SubCmd::AddLayerOptions {
                name: Some(ref n),
                ref blend,
                opacity,
                clipped: true,
            } if n == "Shade" && blend == "multiply" && (opacity - 0.5).abs() < 1e-6
        ));

        let cli =
            Cli::try_parse_from(["photon-image-editorctl", "move-mask", "3", "-12", "8"]).unwrap();
        assert!(matches!(
            cli.command,
            SubCmd::MoveMask {
                layer_id: 3,
                x: -12,
                y: 8,
                gesture_id: None
            }
        ));

        let cli = Cli::try_parse_from(["photon-image-editorctl", "set-mask-linked", "3", "false"])
            .unwrap();
        assert!(matches!(
            cli.command,
            SubCmd::SetMaskLinked {
                layer_id: 3,
                linked: false
            }
        ));

        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "transfer-mask",
            "1",
            "2",
            "--copy",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            SubCmd::TransferMask {
                from_layer_id: 1,
                to_layer_id: 2,
                copy: true
            }
        ));
    }

    #[test]
    fn parse_brush_helpers() {
        assert_eq!(parse_brush_kind("brush"), Ok(BrushKind::Brush));
        assert_eq!(parse_brush_kind("Eraser"), Ok(BrushKind::Eraser));
        assert!(parse_brush_kind("pencil").is_err());

        assert_eq!(parse_hex_rgba("#FFFFFF"), Ok([255, 255, 255, 255]));
        assert_eq!(parse_hex_rgba("#112233"), Ok([0x11, 0x22, 0x33, 0xFF]));
        assert_eq!(parse_hex_rgba("#11223380"), Ok([0x11, 0x22, 0x33, 0x80]));
        assert_eq!(parse_hex_rgba("aabbccdd"), Ok([0xAA, 0xBB, 0xCC, 0xDD]));
        assert!(parse_hex_rgba("#FFF").is_err());
        assert!(parse_hex_rgba("#GGGGGG").is_err());
        assert!(parse_hex_rgba("not-a-color").is_err());

        let pts = parse_brush_points(&["10,20".to_owned(), "120.5,80.25".to_owned()]).unwrap();
        assert_eq!(pts, vec![[10.0, 20.0], [120.5, 80.25]]);
        assert!(parse_brush_points(&[]).is_err());
        assert!(parse_brush_points(&["10".to_owned()]).is_err());
        assert!(parse_brush_points(&["10,20,30".to_owned()]).is_err());
        assert!(parse_brush_points(&["NaN,10".to_owned()]).is_err());
    }

    #[test]
    fn cli_parses_brush_stroke_and_paint_tools() {
        for (arg, expected) in [
            ("brush", EditorTool::Brush),
            ("eraser", EditorTool::Eraser),
            ("eyedropper", EditorTool::Eyedropper),
        ] {
            let cli = Cli::try_parse_from(["photon-image-editorctl", "set-tool", arg]).unwrap();
            match cli.command {
                SubCmd::SetTool { tool } => assert_eq!(EditorTool::from(tool), expected),
                other => panic!("unexpected command: {other:?}"),
            }
        }

        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "brush-stroke",
            "--points",
            "10,10",
            "120,80",
            "--size",
            "32",
            "--hardness",
            "0.5",
            "--opacity",
            "0.75",
            "--flow",
            "0.6",
            "--spacing",
            "0.2",
            "--color",
            "#FF3366CC",
        ])
        .unwrap();
        match cli.command {
            SubCmd::BrushStroke {
                points,
                kind,
                size,
                hardness,
                opacity,
                flow,
                spacing,
                color,
            } => {
                assert_eq!(parse_brush_kind(&kind), Ok(BrushKind::Brush));
                assert_eq!(parse_hex_rgba(&color), Ok([0xFF, 0x33, 0x66, 0xCC]));
                assert_eq!(
                    parse_brush_points(&points),
                    Ok(vec![[10.0, 10.0], [120.0, 80.0]])
                );
                assert!((size - 32.0).abs() < 1e-6);
                assert!((hardness - 0.5).abs() < 1e-6);
                assert!((opacity - 0.75).abs() < 1e-6);
                assert!((flow - 0.6).abs() < 1e-6);
                assert!((spacing - 0.2).abs() < 1e-6);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "brush-stroke",
            "--kind",
            "eraser",
            "--points",
            "5,5 15,25",
        ])
        .unwrap();
        match cli.command {
            SubCmd::BrushStroke {
                points,
                kind,
                size,
                hardness,
                opacity,
                flow,
                spacing,
                color,
            } => {
                assert_eq!(parse_brush_kind(&kind), Ok(BrushKind::Eraser));
                assert_eq!(parse_hex_rgba(&color), Ok([255, 255, 255, 255]));
                assert_eq!(
                    parse_brush_points(&points),
                    Ok(vec![[5.0, 5.0], [15.0, 25.0]])
                );
                assert!((size - 24.0).abs() < 1e-6);
                assert!((hardness - 0.8).abs() < 1e-6);
                assert!((opacity - 1.0).abs() < 1e-6);
                assert!((flow - 1.0).abs() < 1e-6);
                assert!((spacing - 0.15).abs() < 1e-6);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn cli_parses_crop_tool_and_crop_canvas() {
        let cli = Cli::try_parse_from(["photon-image-editorctl", "set-tool", "crop"]).unwrap();
        match cli.command {
            SubCmd::SetTool { tool } => assert_eq!(EditorTool::from(tool), EditorTool::Crop),
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "crop-canvas",
            "-10",
            "20",
            "300",
            "220",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            SubCmd::CropCanvas {
                x0: -10,
                y0: 20,
                x1: 300,
                y1: 220,
            }
        ));
    }

    #[test]
    fn cli_parses_resize_canvas_and_resize_image() {
        assert_eq!(parse_resample("nearest"), Ok(EditorResample::Nearest));
        assert_eq!(parse_resample("bilinear"), Ok(EditorResample::Bilinear));
        assert_eq!(parse_resample("bicubic"), Ok(EditorResample::Bicubic));
        assert_eq!(parse_resample("gaussian"), Ok(EditorResample::Gaussian));
        assert_eq!(parse_resample("lanczos"), Ok(EditorResample::Lanczos));
        assert!(parse_resample("invalid").is_err());

        assert_eq!(parse_canvas_background("transparent"), Ok(None));
        assert_eq!(parse_canvas_background("white"), Ok(Some([255, 255, 255])));
        assert_eq!(parse_canvas_background("black"), Ok(Some([0, 0, 0])));
        assert_eq!(
            parse_canvas_background("#1A2B3C"),
            Ok(Some([0x1A, 0x2B, 0x3C]))
        );
        assert!(parse_canvas_background("#11223344").is_err());

        assert_eq!(parse_pad_color("transparent"), Ok([0, 0, 0, 0]));
        assert_eq!(parse_pad_color("white"), Ok([255, 255, 255, 255]));
        assert_eq!(parse_pad_color("#11223344"), Ok([0x11, 0x22, 0x33, 0x44]));

        let cli = Cli::try_parse_from([
            "photon-image-editorctl",
            "resize-canvas",
            "1200",
            "900",
            "--anchor-x",
            "0.5",
            "--anchor-y",
            "1.0",
            "--background",
            "#224466",
        ])
        .unwrap();
        match cli.command {
            SubCmd::ResizeCanvas {
                width,
                height,
                anchor_x,
                anchor_y,
                background,
            } => {
                assert_eq!((width, height), (1200, 900));
                assert!((anchor_x - 0.5).abs() < 1e-6);
                assert!((anchor_y - 1.0).abs() < 1e-6);
                assert_eq!(background.as_deref(), Some("#224466"));
                assert_eq!(
                    parse_canvas_background(background.as_deref().unwrap()),
                    Ok(Some([0x22, 0x44, 0x66]))
                );
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli_default_canvas =
            Cli::try_parse_from(["photon-image-editorctl", "resize-canvas", "800", "600"]).unwrap();
        match cli_default_canvas.command {
            SubCmd::ResizeCanvas {
                width,
                height,
                anchor_x,
                anchor_y,
                background,
            } => {
                assert_eq!((width, height), (800, 600));
                assert!((anchor_x - 0.0).abs() < 1e-6);
                assert!((anchor_y - 0.0).abs() < 1e-6);
                assert_eq!(background, None);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli_img = Cli::try_parse_from([
            "photon-image-editorctl",
            "resize-image",
            "640",
            "480",
            "--resample",
            "lanczos",
            "--pad-color",
            "white",
        ])
        .unwrap();
        match cli_img.command {
            SubCmd::ResizeImage {
                width,
                height,
                resample,
                pad_color,
            } => {
                assert_eq!((width, height), (640, 480));
                assert_eq!(parse_resample(&resample), Ok(EditorResample::Lanczos));
                assert_eq!(
                    pad_color.as_deref().map(parse_pad_color),
                    Some(Ok([255, 255, 255, 255]))
                );
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli_img_default =
            Cli::try_parse_from(["photon-image-editorctl", "resize-image", "320", "240"]).unwrap();
        match cli_img_default.command {
            SubCmd::ResizeImage {
                width,
                height,
                resample,
                pad_color,
            } => {
                assert_eq!((width, height), (320, 240));
                assert_eq!(parse_resample(&resample), Ok(EditorResample::Bicubic));
                assert_eq!(pad_color, None);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
