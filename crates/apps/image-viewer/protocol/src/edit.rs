//! Quick Edit (rotate / flip / crop / resize) and Export / Print-to-PDF contracts.
//!
//! Mirrors [`crate::plugin`] conventions: descriptor-only journal entries, no pixels in any
//! command or journal payload, and deterministic `fnv1a64` checksums.

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One non-destructive edit step in the Quick Edit stack.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ViewerEditOp {
    /// Clockwise rotation in `90°` steps (`1..=3`).
    Rotate {
        quarters: u8,
    },
    FlipHorizontal,
    FlipVertical,
    /// Normalized crop rect (`0.0..=1.0`) in the *current* stack coordinate space.
    Crop {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    /// Absolute target size in pixels.
    Resize {
        width: u32,
        height: u32,
        #[serde(default)]
        resample: ViewerResample,
        /// When `Some`, preserve aspect ratio inside `width × height` and fill margins with RGBA.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pad_rgba: Option<[u8; 4]>,
    },
}

impl ViewerEditOp {
    /// Clamp into a safe range and drop the step when it cannot change pixels.
    pub fn sanitized(&self) -> Option<Self> {
        match *self {
            Self::Rotate { quarters } => {
                let quarters = quarters % 4;
                (quarters != 0).then_some(Self::Rotate { quarters })
            }
            Self::FlipHorizontal | Self::FlipVertical => Some(*self),
            Self::Crop {
                x,
                y,
                width,
                height,
            } => {
                let x = if x.is_finite() {
                    x.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let y = if y.is_finite() {
                    y.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                // A crop anchored on (or past) the far edge has no room to grow. Keep the
                // smallest legal span instead of letting `clamp` see `min > max` (which panics
                // in debug builds); the pixel pipeline floors the result to one pixel.
                const MIN_CROP_SPAN: f32 = 1e-3;
                let max_w = (1.0 - x).max(MIN_CROP_SPAN);
                let max_h = (1.0 - y).max(MIN_CROP_SPAN);
                let width = if width.is_finite() {
                    width.clamp(MIN_CROP_SPAN, max_w)
                } else {
                    max_w
                };
                let height = if height.is_finite() {
                    height.clamp(MIN_CROP_SPAN, max_h)
                } else {
                    max_h
                };
                let step = Self::Crop {
                    x,
                    y,
                    width,
                    height,
                };
                (!step.is_noop()).then_some(step)
            }
            Self::Resize {
                width,
                height,
                resample,
                pad_rgba,
            } => Some(Self::Resize {
                width: width.clamp(1, 32_768),
                height: height.clamp(1, 32_768),
                resample,
                pad_rgba,
            }),
        }
    }

    const fn is_noop(&self) -> bool {
        match self {
            Self::Rotate { quarters } => *quarters % 4 == 0,
            Self::Crop {
                x,
                y,
                width,
                height,
            } => *x == 0.0 && *y == 0.0 && *width == 1.0 && *height == 1.0,
            _ => false,
        }
    }

    /// `true` for steps that change the output pixel dimensions.
    pub const fn changes_dimensions(&self) -> bool {
        matches!(
            self,
            Self::Rotate { .. } | Self::Crop { .. } | Self::Resize { .. }
        )
    }

    /// Compact slug used in journal descriptors (`rotate:1`, `crop:0.1,0.2,0.3,0.4`, ...).
    pub fn slug(&self) -> String {
        match self {
            Self::Rotate { quarters } => format!("rotate:{}", quarters % 4),
            Self::FlipHorizontal => "flip_h".to_owned(),
            Self::FlipVertical => "flip_v".to_owned(),
            Self::Crop {
                x,
                y,
                width,
                height,
            } => format!("crop:{x:.4},{y:.4},{width:.4},{height:.4}"),
            Self::Resize {
                width,
                height,
                resample,
                pad_rgba,
            } => match pad_rgba {
                Some([r, g, b, a]) => format!(
                    "resize:{width}x{height}@{}#pad:{r:02x}{g:02x}{b:02x}{a:02x}",
                    resample.slug()
                ),
                None => format!("resize:{width}x{height}@{}", resample.slug()),
            },
        }
    }

    /// Human label for the panel history rows.
    pub fn label(&self) -> String {
        match self {
            Self::Rotate { quarters } => match quarters % 4 {
                1 => "Rotate 90° CW".to_owned(),
                2 => "Rotate 180°".to_owned(),
                3 => "Rotate 90° CCW".to_owned(),
                _ => "Rotate".to_owned(),
            },
            Self::FlipHorizontal => "Flip Horizontal".to_owned(),
            Self::FlipVertical => "Flip Vertical".to_owned(),
            Self::Crop { width, height, .. } => {
                format!("Crop {:.0}×{:.0}%", width * 100.0, height * 100.0)
            }
            Self::Resize {
                width,
                height,
                pad_rgba,
                ..
            } => {
                if pad_rgba.is_some() {
                    format!("Resize Pad {width}×{height}")
                } else {
                    format!("Resize {width}×{height}")
                }
            }
        }
    }
}

/// Resampling kernel for [`ViewerEditOp::Resize`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerResample {
    Nearest,
    #[default]
    Bilinear,
    Bicubic,
    Gaussian,
    Lanczos,
}

impl ViewerResample {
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

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Nearest => "nearest",
            Self::Bilinear => "bilinear",
            Self::Bicubic => "bicubic",
            Self::Gaussian => "gaussian",
            Self::Lanczos => "lanczos",
        }
    }
}

/// Request body for [`crate::ViewerCommand::ApplyEdits`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerEditRequest {
    /// Committed edit stack, applied top to bottom.
    #[serde(default)]
    pub ops: Vec<ViewerEditOp>,
    /// Keep the viewer's display-only rotation/flip (`rotation_deg` / `flip_h` / `flip_v`)
    /// in the output so an export matches what the user sees.
    #[serde(default = "default_true")]
    pub include_view_transform: bool,
    /// Color & Light session adjustments baked into the output.
    #[serde(default = "default_true")]
    pub include_color_adjust: bool,
    /// Explicit Color & Light values to bake in.
    ///
    /// `None` means *use the viewer's live session adjustments* (`viewer-core` fills this in from
    /// the running session), so an export or printed page matches the screen by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ViewerColorAdjust>,
}

fn default_true() -> bool {
    true
}

impl Default for ViewerEditRequest {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            include_view_transform: true,
            include_color_adjust: true,
            color: None,
        }
    }
}

impl ViewerEditRequest {
    /// Normalize every step, dropping no-ops.
    pub fn sanitized(&self) -> Self {
        Self {
            ops: self
                .ops
                .iter()
                .filter_map(ViewerEditOp::sanitized)
                .collect(),
            include_view_transform: self.include_view_transform,
            include_color_adjust: self.include_color_adjust,
            color: self.color.filter(|c| c.is_finite()),
        }
    }

    /// `true` when the request carries no edit step at all.
    ///
    /// This deliberately ignores `include_view_transform` / `include_color_adjust`: those default
    /// to `true` (an export should match what the user sees) and describe *context* to bake in,
    /// not an edit the user staged.
    pub fn is_identity(&self) -> bool {
        self.ops.iter().all(|op| op.sanitized().is_none())
    }
}

/// Color & Light session adjustments as carried over IPC / CLI / MCP.
///
/// Mirrors the L2 `comp_image::ColorAdjustParams` field-for-field so `viewer-core` can convert it
/// without `viewer-protocol` depending on `comp-image`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerColorAdjust {
    #[serde(default)]
    pub exposure: f32,
    #[serde(default)]
    pub brightness: f32,
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub highlights: f32,
    #[serde(default)]
    pub shadows: f32,
    #[serde(default)]
    pub saturation: f32,
    #[serde(default)]
    pub warmth: f32,
    #[serde(default)]
    pub tint: f32,
}

impl ViewerColorAdjust {
    /// `true` when every field is exactly the identity value.
    pub fn is_identity(&self) -> bool {
        self.exposure == 0.0
            && self.brightness == 0.0
            && self.contrast == 0.0
            && self.highlights == 0.0
            && self.shadows == 0.0
            && self.saturation == 0.0
            && self.warmth == 0.0
            && self.tint == 0.0
    }

    fn is_finite(&self) -> bool {
        [
            self.exposure,
            self.brightness,
            self.contrast,
            self.highlights,
            self.shadows,
            self.saturation,
            self.warmth,
            self.tint,
        ]
        .iter()
        .all(|v| v.is_finite())
    }
}

/// Output container for [`crate::ViewerCommand::ExportImage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerExportFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Tiff,
    Bmp,
    Tga,
    Qoi,
    Gif,
    Ico,
    Pnm,
    Hdr,
    Exr,
    Farbfeld,
    /// One image per PDF page via the built-in L2 writer.
    Pdf,
}

impl ViewerExportFormat {
    pub const ALL: [Self; 14] = [
        Self::Png,
        Self::Jpeg,
        Self::Webp,
        Self::Tiff,
        Self::Bmp,
        Self::Tga,
        Self::Qoi,
        Self::Gif,
        Self::Ico,
        Self::Pnm,
        Self::Hdr,
        Self::Exr,
        Self::Farbfeld,
        Self::Pdf,
    ];

    /// Canonical file extension (no dot).
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Tiff => "tiff",
            Self::Bmp => "bmp",
            Self::Tga => "tga",
            Self::Qoi => "qoi",
            Self::Gif => "gif",
            Self::Ico => "ico",
            Self::Pnm => "ppm",
            Self::Hdr => "hdr",
            Self::Exr => "exr",
            Self::Farbfeld => "ff",
            Self::Pdf => "pdf",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Tiff => "TIFF",
            Self::Bmp => "BMP",
            Self::Tga => "TGA",
            Self::Qoi => "QOI",
            Self::Gif => "GIF",
            Self::Ico => "ICO",
            Self::Pnm => "PPM / PNM",
            Self::Hdr => "HDR",
            Self::Exr => "OpenEXR",
            Self::Farbfeld => "Farbfeld",
            Self::Pdf => "PDF",
        }
    }

    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Tiff => "image/tiff",
            Self::Bmp => "image/bmp",
            Self::Tga => "image/x-tga",
            Self::Qoi => "image/qoi",
            Self::Gif => "image/gif",
            Self::Ico => "image/x-icon",
            Self::Pnm => "image/x-portable-pixmap",
            Self::Hdr => "image/vnd.radiance",
            Self::Exr => "image/x-exr",
            Self::Farbfeld => "image/x-farbfeld",
            Self::Pdf => "application/pdf",
        }
    }

    pub const fn is_pdf(self) -> bool {
        matches!(self, Self::Pdf)
    }

    /// Whether the format supports toggling between RGBA and flattened RGB output.
    pub const fn supports_optional_alpha(self) -> bool {
        matches!(
            self,
            Self::Png
                | Self::Webp
                | Self::Tiff
                | Self::Bmp
                | Self::Tga
                | Self::Qoi
                | Self::Pnm
                | Self::Exr
        )
    }

    /// Infer the format from a path extension, returning `None` for non-writable formats (e.g. RAW/HEIC/SVG/PDF).
    pub fn try_from_raster_path(path: &Path) -> Option<Self> {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => Some(Self::Png),
            Some("jpg" | "jpeg" | "jpe" | "jfif") => Some(Self::Jpeg),
            Some("webp") => Some(Self::Webp),
            Some("tif" | "tiff") => Some(Self::Tiff),
            Some("bmp") => Some(Self::Bmp),
            Some("tga") => Some(Self::Tga),
            Some("qoi") => Some(Self::Qoi),
            Some("gif") => Some(Self::Gif),
            Some("ico") => Some(Self::Ico),
            Some("ppm" | "pnm" | "pam") => Some(Self::Pnm),
            Some("hdr") => Some(Self::Hdr),
            Some("exr") => Some(Self::Exr),
            Some("ff") => Some(Self::Farbfeld),
            _ => None,
        }
    }

    /// Infer the format from a path extension, defaulting to PNG.
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("pdf") => Self::Pdf,
            _ => Self::try_from_raster_path(path).unwrap_or(Self::Png),
        }
    }
}

/// Paper preset for PDF export / printing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerPdfPaper {
    #[default]
    A4,
    Letter,
    /// One page per image with the page box matching the image aspect.
    FitToImage,
}

impl ViewerPdfPaper {
    pub const ALL: [Self; 3] = [Self::A4, Self::Letter, Self::FitToImage];

    pub const fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "US Letter",
            Self::FitToImage => "Fit to Image",
        }
    }

    /// Page width in PDF points, and page height (`0` = derive from the image aspect).
    pub const fn points(self) -> (f32, f32) {
        match self {
            Self::A4 => (595.28, 841.89),
            Self::Letter => (612.0, 792.0),
            Self::FitToImage => (595.28, 0.0),
        }
    }
}

/// How the PDF page box receives the image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerPdfFit {
    /// Scale down only, never upscale beyond the source resolution.
    #[default]
    Contain,
    /// Fill the printable box, cropping overflow via the page box.
    Cover,
    /// Stretch to the printable box, ignoring the aspect ratio.
    Stretch,
}

impl ViewerPdfFit {
    pub const ALL: [Self; 3] = [Self::Contain, Self::Cover, Self::Stretch];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Contain => "Contain",
            Self::Cover => "Cover",
            Self::Stretch => "Stretch",
        }
    }
}

/// PDF layout knobs shared by export and print.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPdfLayout {
    #[serde(default)]
    pub paper: ViewerPdfPaper,
    #[serde(default)]
    pub fit: ViewerPdfFit,
    /// Margin in PDF points on every side.
    #[serde(default = "default_pdf_margin_pt")]
    pub margin_pt: f32,
}

fn default_pdf_margin_pt() -> f32 {
    18.0
}

impl Default for ViewerPdfLayout {
    fn default() -> Self {
        Self {
            paper: ViewerPdfPaper::A4,
            fit: ViewerPdfFit::Contain,
            margin_pt: default_pdf_margin_pt(),
        }
    }
}

impl ViewerPdfLayout {
    pub fn sanitized(&self) -> Self {
        Self {
            paper: self.paper,
            fit: self.fit,
            margin_pt: if self.margin_pt.is_finite() {
                self.margin_pt.clamp(0.0, 144.0)
            } else {
                default_pdf_margin_pt()
            },
        }
    }
}

/// PNG compression preset for [`ViewerExportOptions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerPngCompression {
    #[default]
    Default,
    Fast,
    Best,
    Uncompressed,
}

impl ViewerPngCompression {
    pub const ALL: [Self; 4] = [Self::Default, Self::Fast, Self::Best, Self::Uncompressed];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Fast => "Fast",
            Self::Best => "Best (Smallest)",
            Self::Uncompressed => "Uncompressed",
        }
    }
}

/// PNG scanline filter preset for [`ViewerExportOptions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerPngFilter {
    #[default]
    Adaptive,
    Paeth,
    Sub,
    Up,
    Avg,
    NoFilter,
}

impl ViewerPngFilter {
    pub const ALL: [Self; 6] = [
        Self::Adaptive,
        Self::Paeth,
        Self::Sub,
        Self::Up,
        Self::Avg,
        Self::NoFilter,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Adaptive => "Adaptive",
            Self::Paeth => "Paeth",
            Self::Sub => "Sub",
            Self::Up => "Up",
            Self::Avg => "Average",
            Self::NoFilter => "None",
        }
    }
}

/// TIFF compression algorithm for [`ViewerExportOptions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerTiffCompression {
    #[default]
    Uncompressed,
    Lzw,
    Deflate,
    Packbits,
}

impl ViewerTiffCompression {
    pub const ALL: [Self; 4] = [Self::Uncompressed, Self::Lzw, Self::Deflate, Self::Packbits];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Uncompressed => "Uncompressed",
            Self::Lzw => "LZW",
            Self::Deflate => "Deflate (ZIP)",
            Self::Packbits => "PackBits",
        }
    }
}

/// Background color used when flattening transparent pixels into non-alpha formats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerAlphaMatte {
    #[default]
    White,
    Black,
    Gray,
}

impl ViewerAlphaMatte {
    pub const ALL: [Self; 3] = [Self::White, Self::Black, Self::Gray];

    pub const fn label(self) -> &'static str {
        match self {
            Self::White => "White",
            Self::Black => "Black",
            Self::Gray => "Neutral Gray",
        }
    }

    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Self::White => [255, 255, 255],
            Self::Black => [0, 0, 0],
            Self::Gray => [128, 128, 128],
        }
    }
}

/// Format-specific raster encoding options for [`ViewerExportRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerExportOptions {
    #[serde(default)]
    pub png_compression: ViewerPngCompression,
    #[serde(default)]
    pub png_filter: ViewerPngFilter,
    #[serde(default)]
    pub tiff_compression: ViewerTiffCompression,
    #[serde(default = "default_true")]
    pub include_alpha: bool,
    #[serde(default)]
    pub alpha_matte: ViewerAlphaMatte,
    #[serde(default)]
    pub pnm_ascii: bool,
    #[serde(default = "default_ico_max_size")]
    pub ico_max_size: u16,
}

fn default_ico_max_size() -> u16 {
    256
}

impl Default for ViewerExportOptions {
    fn default() -> Self {
        Self {
            png_compression: ViewerPngCompression::Default,
            png_filter: ViewerPngFilter::Adaptive,
            tiff_compression: ViewerTiffCompression::Uncompressed,
            include_alpha: true,
            alpha_matte: ViewerAlphaMatte::White,
            pnm_ascii: false,
            ico_max_size: default_ico_max_size(),
        }
    }
}

impl ViewerExportOptions {
    pub fn sanitized(&self) -> Self {
        Self {
            png_compression: self.png_compression,
            png_filter: self.png_filter,
            tiff_compression: self.tiff_compression,
            include_alpha: self.include_alpha,
            alpha_matte: self.alpha_matte,
            pnm_ascii: self.pnm_ascii,
            ico_max_size: self.ico_max_size.clamp(16, 256),
        }
    }
}

/// Request body for [`crate::ViewerCommand::ExportImage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerExportRequest {
    /// Destination file. The extension wins over `format` when they disagree.
    pub path: String,
    #[serde(default)]
    pub format: ViewerExportFormat,
    /// JPEG quality (`10..=100`).
    #[serde(default = "default_jpeg_quality")]
    pub quality: u8,
    #[serde(default)]
    pub options: ViewerExportOptions,
    #[serde(default)]
    pub layout: ViewerPdfLayout,
    #[serde(default)]
    pub edits: ViewerEditRequest,
}

fn default_jpeg_quality() -> u8 {
    90
}

impl ViewerExportRequest {
    pub fn sanitized(&self) -> Self {
        Self {
            path: self.path.clone(),
            format: self.format,
            quality: self.quality.clamp(10, 100),
            options: self.options.sanitized(),
            layout: self.layout.sanitized(),
            edits: self.edits.sanitized(),
        }
    }

    /// Format actually written (extension-aware).
    pub fn effective_format(&self) -> ViewerExportFormat {
        ViewerExportFormat::from_path(Path::new(&self.path))
    }
}

/// Request body for [`crate::ViewerCommand::PrintImage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPrintRequest {
    /// CUPS queue name (`None` = the system default printer).
    #[serde(default)]
    pub printer: Option<String>,
    /// Keep the generated PDF at this path after submitting the job.
    #[serde(default)]
    pub pdf_path: Option<String>,
    #[serde(default)]
    pub layout: ViewerPdfLayout,
    #[serde(default)]
    pub edits: ViewerEditRequest,
    /// Explicit page count request; `None` sends the whole playlist.
    #[serde(default)]
    pub pages: Option<u32>,
}

impl ViewerPrintRequest {
    pub fn sanitized(&self) -> Self {
        Self {
            printer: self
                .printer
                .as_ref()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty()),
            pdf_path: self
                .pdf_path
                .as_ref()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty()),
            layout: self.layout.sanitized(),
            edits: self.edits.sanitized(),
            pages: self.pages.filter(|n| *n > 0),
        }
    }
}

/// One discovered CUPS destination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPrintDestination {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `true` for the queue `lpstat -d` reports as default.
    #[serde(default)]
    pub is_default: bool,
    /// `true` when `lpstat` reported the queue as accepting jobs.
    #[serde(default = "default_true")]
    pub accepting: bool,
}

/// Result payload attached to `ExportImage` / `PrintImage` responses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerExportResult {
    pub path: String,
    pub format: ViewerExportFormat,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    #[serde(default)]
    pub pages: u32,
    #[serde(default)]
    pub edit_ops: Vec<String>,
    /// Deterministic descriptor checksum (never contains pixels or paths).
    pub checksum: String,
}

impl ViewerExportResult {
    pub fn checksum_for(
        format: ViewerExportFormat,
        width: u32,
        height: u32,
        ops: &[String],
    ) -> String {
        fn fnv1a64(bytes: &[u8]) -> u64 {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash
        }
        let descriptor = format!("{}|{width}x{height}|{}", format.extension(), ops.join(","));
        format!("fnv1a64:{:016x}", fnv1a64(descriptor.as_bytes()))
    }
}

/// Journal-safe descriptor for an export / print job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerExportJournalEntry {
    /// `export` or `print`.
    pub kind: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub pages: u32,
    pub edit_ops: Vec<String>,
    /// Basename only, so the journal never records absolute user paths.
    pub output_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<String>,
    /// Color & Light adjustments baked into the output (`None` = none applied).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ViewerColorAdjust>,
}

impl ViewerExportJournalEntry {
    pub fn checksum(&self) -> String {
        fn fnv1a64(bytes: &[u8]) -> u64 {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash
        }
        let mut descriptor = format!(
            "{}|{}|{}x{}|pages={}|out={}|ops={}",
            self.kind,
            self.format,
            self.width,
            self.height,
            self.pages,
            self.output_name,
            self.edit_ops.join(",")
        );
        if let Some(printer) = &self.printer {
            descriptor.push_str("|printer=");
            descriptor.push_str(printer);
        }
        if let Some(c) = &self.color {
            descriptor.push_str(&format!(
                "|color={:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
                c.exposure,
                c.brightness,
                c.contrast,
                c.highlights,
                c.shadows,
                c.saturation,
                c.warmth,
                c.tint
            ));
        }
        format!("fnv1a64:{:016x}", fnv1a64(descriptor.as_bytes()))
    }

    pub fn output_name_of(path: &Path) -> String {
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("export")
            .to_owned()
    }
}

/// Editing state projected into [`crate::ViewerState`] for GUI + IPC consumers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerEditState {
    /// Committed stack (`Apply` appends here).
    #[serde(default)]
    pub stack: Vec<ViewerEditOp>,
    /// Redo tail (`Undo` moves the last committed step here).
    #[serde(default)]
    pub redo: Vec<ViewerEditOp>,
    /// Size after applying the whole stack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_size: Option<[u32; 2]>,
    /// Monotonic counter bumped on every stack mutation, used for texture-cache keys.
    #[serde(default)]
    pub revision: u64,
    /// Latest successful export, for the status line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_export: Option<ViewerExportResult>,
}

impl ViewerEditState {
    /// `true` when there is anything to Apply, Reset, Undo, or Redo.
    pub fn is_dirty(&self) -> bool {
        !self.stack.is_empty() || !self.redo.is_empty()
    }

    pub fn can_undo(&self) -> bool {
        !self.stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Convert the display-only view transform (`rotation_deg` + flips) into edit steps so an
/// export reproduces exactly what the viewer shows.
pub fn view_transform_ops(rotation_deg: i16, flip_h: bool, flip_v: bool) -> Vec<ViewerEditOp> {
    let mut ops = Vec::with_capacity(3);
    let quarters = rotation_deg.rem_euclid(360) / 90;
    if quarters != 0 {
        ops.push(ViewerEditOp::Rotate {
            quarters: quarters as u8,
        });
    }
    if flip_h {
        ops.push(ViewerEditOp::FlipHorizontal);
    }
    if flip_v {
        ops.push(ViewerEditOp::FlipVertical);
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_ops_sanitize_and_slug() {
        assert!(ViewerEditOp::Rotate { quarters: 0 }.sanitized().is_none());
        assert!(ViewerEditOp::Rotate { quarters: 4 }.sanitized().is_none());
        assert_eq!(
            ViewerEditOp::Rotate { quarters: 5 }.sanitized(),
            Some(ViewerEditOp::Rotate { quarters: 1 })
        );
        assert!(
            ViewerEditOp::Crop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0
            }
            .sanitized()
            .is_none()
        );
        let Some(ViewerEditOp::Crop {
            x,
            y,
            width,
            height,
        }) = ViewerEditOp::Crop {
            x: f32::NAN,
            y: 2.0,
            width: 9.0,
            height: -1.0,
        }
        .sanitized()
        else {
            panic!("crop should survive sanitization");
        };
        assert_eq!((x, y), (0.0, 1.0));
        assert!(width > 0.0 && height > 0.0);

        // A crop anchored on the far edge sanitizes instead of panicking (`min > max` clamp)
        // and collapses to the smallest legal span.
        let Some(ViewerEditOp::Crop { width, height, .. }) = ViewerEditOp::Crop {
            x: 1.0,
            y: 1.0,
            width: 0.5,
            height: 0.5,
        }
        .sanitized() else {
            panic!("edge-anchored crop should still sanitize");
        };
        assert!(width > 0.0 && height > 0.0 && width <= 0.5 && height <= 0.5);

        assert_eq!(
            ViewerEditOp::Rotate { quarters: 3 }.slug(),
            "rotate:3".to_owned()
        );
        assert_eq!(
            ViewerEditOp::Resize {
                width: 800,
                height: 600,
                resample: ViewerResample::Lanczos,
                pad_rgba: None,
            }
            .slug(),
            "resize:800x600@lanczos".to_owned()
        );
        assert_eq!(ViewerEditOp::FlipVertical.slug(), "flip_v");
    }

    #[test]
    fn request_sanitization_drops_noops_and_clamps_quality() {
        let request = ViewerEditRequest {
            ops: vec![
                ViewerEditOp::Rotate { quarters: 0 },
                ViewerEditOp::FlipHorizontal,
            ],
            include_view_transform: false,
            include_color_adjust: false,
            color: None,
        }
        .sanitized();
        assert_eq!(request.ops, vec![ViewerEditOp::FlipHorizontal]);
        assert!(!request.is_identity());
        assert!(ViewerEditRequest::default().is_identity());

        let export = ViewerExportRequest {
            path: "/tmp/out.pdf".to_owned(),
            format: ViewerExportFormat::Png,
            quality: 250,
            options: ViewerExportOptions::default(),
            layout: ViewerPdfLayout::default(),
            edits: ViewerEditRequest::default(),
        }
        .sanitized();
        assert_eq!(export.quality, 100);
        assert_eq!(export.effective_format(), ViewerExportFormat::Pdf);
    }

    #[test]
    fn export_format_is_inferred_from_extension() {
        for (path, expected) in [
            ("a.png", ViewerExportFormat::Png),
            ("a.JPG", ViewerExportFormat::Jpeg),
            ("a.jpeg", ViewerExportFormat::Jpeg),
            ("a.webp", ViewerExportFormat::Webp),
            ("a.tif", ViewerExportFormat::Tiff),
            ("a.bmp", ViewerExportFormat::Bmp),
            ("a.tga", ViewerExportFormat::Tga),
            ("a.qoi", ViewerExportFormat::Qoi),
            ("a.gif", ViewerExportFormat::Gif),
            ("a.ico", ViewerExportFormat::Ico),
            ("a.ppm", ViewerExportFormat::Pnm),
            ("a.pnm", ViewerExportFormat::Pnm),
            ("a.hdr", ViewerExportFormat::Hdr),
            ("a.exr", ViewerExportFormat::Exr),
            ("a.ff", ViewerExportFormat::Farbfeld),
            ("a.pdf", ViewerExportFormat::Pdf),
            ("noext", ViewerExportFormat::Png),
        ] {
            assert_eq!(
                ViewerExportFormat::from_path(Path::new(path)),
                expected,
                "{path}"
            );
        }
        assert_eq!(ViewerExportFormat::Pdf.mime(), "application/pdf");
    }

    #[test]
    fn view_transform_maps_display_state_to_ops() {
        assert!(view_transform_ops(0, false, false).is_empty());
        assert_eq!(
            view_transform_ops(-90, false, false),
            vec![ViewerEditOp::Rotate { quarters: 3 }]
        );
        assert_eq!(
            view_transform_ops(450, true, true),
            vec![
                ViewerEditOp::Rotate { quarters: 1 },
                ViewerEditOp::FlipHorizontal,
                ViewerEditOp::FlipVertical
            ]
        );
    }

    #[test]
    fn journal_checksum_is_stable_and_path_free() {
        let entry = ViewerExportJournalEntry {
            kind: "export".to_owned(),
            format: "pdf".to_owned(),
            width: 800,
            height: 600,
            pages: 1,
            edit_ops: vec!["rotate:1".to_owned()],
            output_name: "out.pdf".to_owned(),
            printer: None,
            color: None,
        };
        let a = entry.checksum();
        assert_eq!(a, entry.clone().checksum());
        assert!(a.starts_with("fnv1a64:"));
        let mut other = entry.clone();
        other.pages = 2;
        assert_ne!(a, other.checksum());
        assert_eq!(
            ViewerExportJournalEntry::output_name_of(Path::new("/home/u/Pictures/x.png")),
            "x.png"
        );
        assert!(matches!(
            ViewerExportResult::checksum_for(ViewerExportFormat::Png, 10, 10, &[]).as_str(),
            s if s.starts_with("fnv1a64:")
        ));
    }

    #[test]
    fn edit_state_reports_undo_redo_availability() {
        let mut state = ViewerEditState::default();
        assert!(!state.is_dirty());
        state.stack.push(ViewerEditOp::FlipHorizontal);
        assert!(state.can_undo() && !state.can_redo() && state.is_dirty());
        state.redo.push(state.stack.pop().unwrap());
        assert!(!state.can_undo() && state.can_redo() && state.is_dirty());
    }

    #[test]
    fn print_request_sanitization_trims_blanks() {
        let req = ViewerPrintRequest {
            printer: Some("   ".to_owned()),
            pdf_path: Some(String::new()),
            layout: ViewerPdfLayout {
                paper: ViewerPdfPaper::Letter,
                fit: ViewerPdfFit::Stretch,
                margin_pt: f32::INFINITY,
            },
            edits: ViewerEditRequest::default(),
            pages: Some(0),
        }
        .sanitized();
        assert!(req.printer.is_none());
        assert!(req.pdf_path.is_none());
        assert_eq!(req.layout.margin_pt, 18.0);
        assert!(req.pages.is_none());
    }
}
