//! Typed batch image operation DTOs for `photon-image-manager` (`0%` GUI / decoder / runtime).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_jpeg_quality() -> u8 {
    94
}

/// How batch outputs are written to disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchOutputMode {
    /// Backup original to `<file>.bak` (only when `.bak` does not exist) and overwrite atomically.
    #[default]
    OverwriteWithBackup,
    /// Write a non-overwriting sibling file `<stem>_<action>.<ext>`.
    SaveAlongside,
    /// Write into an explicit destination directory (non-overwriting).
    OutputFolder,
}

/// Output configuration shared by each separated batch command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BatchOutputOptions {
    #[serde(default)]
    pub mode: BatchOutputMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_folder: Option<String>,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
}

impl Default for BatchOutputOptions {
    fn default() -> Self {
        Self {
            mode: BatchOutputMode::OverwriteWithBackup,
            output_folder: None,
            jpeg_quality: default_jpeg_quality(),
        }
    }
}

/// Kind of separated batch action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchActionKind {
    Rotate,
    Flip,
    Resize,
    Crop,
}

impl BatchActionKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rotate => "Batch Rotate",
            Self::Flip => "Batch Flip",
            Self::Resize => "Batch Resize",
            Self::Crop => "Batch Crop",
        }
    }

    pub const fn file_suffix(self) -> &'static str {
        match self {
            Self::Rotate => "_rotated",
            Self::Flip => "_flipped",
            Self::Resize => "_resized",
            Self::Crop => "_cropped",
        }
    }
}

/// Rotation angle for `BatchRotate`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchRotateAngle {
    #[default]
    Cw90,
    Deg180,
    Ccw90,
}

impl BatchRotateAngle {
    pub const fn quarters_cw(self) -> u8 {
        match self {
            Self::Cw90 => 1,
            Self::Deg180 => 2,
            Self::Ccw90 => 3,
        }
    }
}

/// Flip direction for `BatchFlip`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchFlipAxis {
    #[default]
    Horizontal,
    Vertical,
    Both,
}

/// Resize mode for `BatchResize`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchResizeMode {
    /// Fit within `width × height` preserving aspect ratio (no padding).
    #[default]
    FitKeepAspect,
    /// Fit within `width × height` preserving aspect ratio, centered on an exact `width × height`
    /// canvas filled with `pad_color_rgba`.
    PadKeepAspect,
    /// Exact `width × height`, stretching if aspect ratios differ.
    StretchExact,
}

/// Resampling kernel for `BatchResize`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchResample {
    Nearest,
    Bilinear,
    Bicubic,
    Gaussian,
    #[default]
    Lanczos,
}

/// Coordinate system for `BatchCrop`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchCropCoordMode {
    /// Explicit top-left `(x, y)` origin + `(width, height)`.
    Xy,
    /// 9-point anchor position + `(width, height)`.
    #[default]
    Anchor,
}

/// Unit for `BatchCrop` dimensions and offsets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchCropUnit {
    #[default]
    Pixels,
    Percent,
}

/// 9-point anchor for `BatchCrop` in `Anchor` coordinate mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchCropAnchor {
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

/// Per-item outcome inside [`BatchJobSummary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchItemStatus {
    Succeeded,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BatchItemOutcome {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    pub status: BatchItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Live progress snapshot for an active background batch job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BatchJobStatus {
    pub job_id: u64,
    pub action: BatchActionKind,
    pub total: usize,
    pub eligible: usize,
    pub processed: usize,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_file: Option<String>,
    pub running: bool,
    pub cancelled: bool,
}

/// Final structured report returned when a batch job completes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BatchJobSummary {
    pub job_id: u64,
    pub action: BatchActionKind,
    pub total: usize,
    pub eligible: usize,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub cancelled: bool,
    #[serde(default)]
    pub modified_paths: Vec<String>,
    #[serde(default)]
    pub items: Vec<BatchItemOutcome>,
}
