//! `L2` non-destructive pixel edit pipeline (rotate / flip / crop / resize) plus a
//! dependency-light single-page PDF writer used by Viewer print & "Save as PDF".
//!
//! Everything here is pure: a [`EditTransform`] describes an operation stack, [`apply_edits`]
//! produces straight (non-premultiplied) RGBA8 pixels, and [`encode_rgba8_pdf`] packs those
//! pixels into a PDF with one `/DeviceRGB` image XObject per page.
//!
//! Zero GUI / framework / app dependencies.

use flate2::Compression;
use flate2::write::ZlibEncoder;
use image::RgbaImage;
use image::imageops::{self, FilterType};
use std::io::Write;

/// Smallest crop edge either pipeline accepts (guards degenerate PDF pages).
pub const MIN_EDIT_EDGE_PX: u32 = 1;
/// Smallest resize edge accepted (`image::imageops::resize` panics on `0`).
pub const MIN_RESIZE_EDGE_PX: u32 = 1;
/// Largest resize edge accepted, keeps a stray slider from allocating gigabytes.
pub const MAX_RESIZE_EDGE_PX: u32 = 32_768;
/// Upstream `comp-image` decode ceiling, reused as the PDF page guard.
pub const MAX_PDF_EDGE_PX: u32 = 32_768;

/// Interpolation kernel used when resampling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EditResample {
    Nearest,
    #[default]
    Triangle,
    CatmullRom,
    Gaussian,
    Lanczos3,
}

impl EditResample {
    pub const ALL: [Self; 5] = [
        Self::Nearest,
        Self::Triangle,
        Self::CatmullRom,
        Self::Gaussian,
        Self::Lanczos3,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Nearest => "Nearest",
            Self::Triangle => "Bilinear",
            Self::CatmullRom => "Bicubic",
            Self::Gaussian => "Gaussian",
            Self::Lanczos3 => "Lanczos",
        }
    }

    const fn filter(self) -> FilterType {
        match self {
            Self::Nearest => FilterType::Nearest,
            Self::Triangle => FilterType::Triangle,
            Self::CatmullRom => FilterType::CatmullRom,
            Self::Gaussian => FilterType::Gaussian,
            Self::Lanczos3 => FilterType::Lanczos3,
        }
    }
}

/// One revision-able edit step. Order matters: the stack is applied top to bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditTransform {
    /// Clockwise rotation in `90°` steps (`1..=3`; `0` is a no-op).
    Rotate { quarters: u8 },
    /// Mirror the horizontal axis.
    FlipHorizontal,
    /// Mirror the vertical axis.
    FlipVertical,
    /// Normalized crop rect (`0.0..=1.0`) in the *current* coordinate space.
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
        resample: EditResample,
    },
    /// Aspect-preserving resize centered inside `width × height` with `fill_rgba` margin fill.
    ResizePad {
        width: u32,
        height: u32,
        resample: EditResample,
        fill_rgba: [u8; 4],
    },
}

impl EditTransform {
    /// Compact serialization-friendly slug (`rotate:1`, `crop:0.10,0.20,0.50,0.60`, ...).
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
            } => format!(
                "resize:{width}x{height}@{}",
                match resample {
                    EditResample::Nearest => "nearest",
                    EditResample::Triangle => "bilinear",
                    EditResample::CatmullRom => "bicubic",
                    EditResample::Gaussian => "gaussian",
                    EditResample::Lanczos3 => "lanczos",
                }
            ),
            Self::ResizePad {
                width,
                height,
                resample,
                fill_rgba: [r, g, b, a],
            } => format!(
                "resize_pad:{width}x{height}@{}#{r:02x}{g:02x}{b:02x}{a:02x}",
                match resample {
                    EditResample::Nearest => "nearest",
                    EditResample::Triangle => "bilinear",
                    EditResample::CatmullRom => "bicubic",
                    EditResample::Gaussian => "gaussian",
                    EditResample::Lanczos3 => "lanczos",
                }
            ),
        }
    }

    /// Human label for the history list.
    pub fn label(&self) -> String {
        match self {
            Self::Rotate { quarters } => match quarters % 4 {
                1 => "Rotate 90° CW".to_owned(),
                2 => "Rotate 180°".to_owned(),
                3 => "Rotate 90° CCW".to_owned(),
                _ => "Rotate 0°".to_owned(),
            },
            Self::FlipHorizontal => "Flip Horizontal".to_owned(),
            Self::FlipVertical => "Flip Vertical".to_owned(),
            Self::Crop {
                x,
                y,
                width,
                height,
            } => format!(
                "Crop {:.0}%×{:.0}% @ ({x:.2}, {y:.2})",
                width * 100.0,
                height * 100.0
            ),
            Self::Resize { width, height, .. } => format!("Resize {width}×{height}"),
            Self::ResizePad { width, height, .. } => format!("Resize Pad {width}×{height}"),
        }
    }

    /// `true` when this step cannot change the output pixels.
    pub fn is_noop(&self) -> bool {
        match self {
            Self::Rotate { quarters } => quarters % 4 == 0,
            Self::Crop {
                x,
                y,
                width,
                height,
            } => {
                (*x).abs() <= f32::EPSILON
                    && (*y).abs() <= f32::EPSILON
                    && (*width - 1.0).abs() <= 1e-4
                    && (*height - 1.0).abs() <= 1e-4
            }
            _ => false,
        }
    }

    /// Drop the step when it is a no-op, otherwise normalize it into a safe range.
    pub fn sanitized(&self) -> Option<Self> {
        match *self {
            Self::Rotate { quarters } => {
                let q = quarters % 4;
                (q != 0).then_some(Self::Rotate { quarters: q })
            }
            Self::FlipHorizontal | Self::FlipVertical => Some(*self),
            Self::Crop {
                x,
                y,
                width,
                height,
            } => {
                let x = x.clamp(0.0, 1.0);
                let y = y.clamp(0.0, 1.0);
                let width = width.clamp(f32::EPSILON, 1.0 - x);
                let height = height.clamp(f32::EPSILON, 1.0 - y);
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
            } => {
                let width = width.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
                let height = height.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
                Some(Self::Resize {
                    width,
                    height,
                    resample,
                })
            }
            Self::ResizePad {
                width,
                height,
                resample,
                fill_rgba,
            } => {
                let width = width.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
                let height = height.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
                Some(Self::ResizePad {
                    width,
                    height,
                    resample,
                    fill_rgba,
                })
            }
        }
    }
}

/// Result of running an edit stack: tightly packed straight RGBA8 pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedRgba8 {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

impl EditedRgba8 {
    pub fn pixel_bytes(&self) -> usize {
        self.rgba8.len()
    }
}

/// Apply `stack` in order to `rgba8` (`width * height * 4` bytes).
///
/// Returns `Err` when the input buffer does not match the declared dimensions or when a
/// normalized crop would resolve to an empty region.
pub fn apply_edits(
    width: u32,
    height: u32,
    rgba8: &[u8],
    stack: &[EditTransform],
) -> Result<EditedRgba8, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image dimensions overflow usize".to_owned())?;
    if rgba8.len() != expected {
        return Err(format!(
            "rgba8 buffer is {} bytes but {width}x{height} needs {expected}",
            rgba8.len()
        ));
    }

    let mut image = RgbaImage::from_raw(width, height, rgba8.to_vec())
        .ok_or_else(|| "rgba8 buffer does not match dimensions".to_owned())?;

    for step in stack {
        let Some(step) = step.sanitized() else {
            continue;
        };
        image = match step {
            EditTransform::Rotate { quarters } => match quarters % 4 {
                1 => imageops::rotate90(&image),
                2 => imageops::rotate180(&image),
                _ => imageops::rotate270(&image),
            },
            EditTransform::FlipHorizontal => imageops::flip_horizontal(&image),
            EditTransform::FlipVertical => imageops::flip_vertical(&image),
            EditTransform::Crop {
                x,
                y,
                width,
                height,
            } => crop_rgba8_normalized(&image, x, y, width, height)?,
            EditTransform::Resize {
                width,
                height,
                resample,
            } => resize_rgba8(&image, width, height, resample),
            EditTransform::ResizePad {
                width,
                height,
                resample,
                fill_rgba,
            } => resize_rgba8_pad(&image, width, height, resample, fill_rgba),
        };
    }

    let (out_w, out_h) = (image.width(), image.height());
    Ok(EditedRgba8 {
        width: out_w,
        height: out_h,
        rgba8: image.into_raw(),
    })
}

/// Crop a normalized rect out of `image`, clamped to whole pixels inside the source.
pub fn crop_rgba8_normalized(
    image: &RgbaImage,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> Result<RgbaImage, String> {
    let (src_w, src_h) = (image.width(), image.height());
    let x0 = (x.clamp(0.0, 1.0) * src_w as f32).floor() as u32;
    let y0 = (y.clamp(0.0, 1.0) * src_h as f32).floor() as u32;
    let cw = (width.clamp(0.0, 1.0) * src_w as f32).round().max(1.0) as u32;
    let ch = (height.clamp(0.0, 1.0) * src_h as f32).round().max(1.0) as u32;
    let cw = cw.min(src_w.saturating_sub(x0)).max(MIN_EDIT_EDGE_PX);
    let ch = ch.min(src_h.saturating_sub(y0)).max(MIN_EDIT_EDGE_PX);
    if x0 >= src_w || y0 >= src_h {
        return Err("crop rect starts outside the image".to_owned());
    }
    Ok(imageops::crop_imm(image, x0, y0, cw, ch).to_image())
}

/// Resize a tightly-packed straight RGBA8 buffer, returning straight RGBA8 bytes.
///
/// Convenience wrapper over [`resize_rgba8`] for callers that never touch `image` types
/// (the GUI preview cache, for example).
pub fn resize_rgba8_buffer(
    rgba8: &[u8],
    src_width: u32,
    src_height: u32,
    width: u32,
    height: u32,
    resample: EditResample,
) -> Result<(u32, u32, Vec<u8>), String> {
    let expected = (src_width as usize)
        .checked_mul(src_height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image dimensions overflow usize".to_owned())?;
    if rgba8.len() != expected {
        return Err(format!(
            "rgba8 buffer is {} bytes but {src_width}x{src_height} needs {expected}",
            rgba8.len()
        ));
    }
    let image = RgbaImage::from_raw(src_width.max(1), src_height.max(1), rgba8.to_vec())
        .ok_or_else(|| "rgba8 buffer does not match its dimensions".to_owned())?;
    let out = resize_rgba8(&image, width, height, resample);
    let (out_w, out_h) = (out.width(), out.height());
    Ok((out_w, out_h, out.into_raw()))
}

/// Resize `image` to `width × height` using `resample`.
pub fn resize_rgba8(
    image: &RgbaImage,
    width: u32,
    height: u32,
    resample: EditResample,
) -> RgbaImage {
    let width = width.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
    let height = height.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
    imageops::resize(image, width, height, resample.filter())
}

/// 9-point anchor used for anchor-based cropping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::Center,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    /// Resolve top-left pixel origin `(x, y)` for cropping a `crop_w × crop_h` box out of
    /// `src_w × src_h`.
    pub fn resolve_origin(self, src_w: u32, src_h: u32, crop_w: u32, crop_h: u32) -> (u32, u32) {
        let cw = crop_w.min(src_w);
        let ch = crop_h.min(src_h);
        let max_x = src_w.saturating_sub(cw);
        let max_y = src_h.saturating_sub(ch);
        let x = match self {
            Self::TopLeft | Self::MiddleLeft | Self::BottomLeft => 0,
            Self::TopCenter | Self::Center | Self::BottomCenter => max_x / 2,
            Self::TopRight | Self::MiddleRight | Self::BottomRight => max_x,
        };
        let y = match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => 0,
            Self::MiddleLeft | Self::Center | Self::MiddleRight => max_y / 2,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => max_y,
        };
        (x, y)
    }
}

/// Crop an explicit pixel rectangle `(x, y, width, height)` out of `image`.
///
/// Returns `Err` when `(x, y)` lies outside `image` or when `width`/`height` is zero.
pub fn crop_rgba8_pixels(
    image: &RgbaImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<RgbaImage, String> {
    let (src_w, src_h) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Err("crop dimensions must be >= 1 px".to_owned());
    }
    if x >= src_w || y >= src_h {
        return Err(format!(
            "crop origin ({x}, {y}) is outside image bounds ({src_w}×{src_h})"
        ));
    }
    let cw = width.min(src_w.saturating_sub(x)).max(MIN_EDIT_EDGE_PX);
    let ch = height.min(src_h.saturating_sub(y)).max(MIN_EDIT_EDGE_PX);
    Ok(imageops::crop_imm(image, x, y, cw, ch).to_image())
}

/// Crop `width × height` pixels positioned by a 9-point [`CropAnchor`] inside `image`.
pub fn crop_rgba8_anchor(
    image: &RgbaImage,
    anchor: CropAnchor,
    width: u32,
    height: u32,
) -> Result<RgbaImage, String> {
    if width == 0 || height == 0 {
        return Err("crop dimensions must be >= 1 px".to_owned());
    }
    let (src_w, src_h) = (image.width(), image.height());
    let cw = width.min(src_w).max(MIN_EDIT_EDGE_PX);
    let ch = height.min(src_h).max(MIN_EDIT_EDGE_PX);
    let (x, y) = anchor.resolve_origin(src_w, src_h, cw, ch);
    Ok(imageops::crop_imm(image, x, y, cw, ch).to_image())
}

fn rgba8_buf_to_image(rgba8: &[u8], width: u32, height: u32) -> Result<RgbaImage, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image dimensions overflow usize".to_owned())?;
    if rgba8.len() != expected {
        return Err(format!(
            "rgba8 buffer is {} bytes but {width}x{height} needs {expected}",
            rgba8.len()
        ));
    }
    RgbaImage::from_raw(width.max(1), height.max(1), rgba8.to_vec())
        .ok_or_else(|| "rgba8 buffer does not match its dimensions".to_owned())
}

pub fn crop_rgba8_pixels_buffer(
    rgba8: &[u8],
    src_width: u32,
    src_height: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<EditedRgba8, String> {
    let img = rgba8_buf_to_image(rgba8, src_width, src_height)?;
    let out = crop_rgba8_pixels(&img, x, y, width, height)?;
    let (w, h) = out.dimensions();
    Ok(EditedRgba8 {
        width: w,
        height: h,
        rgba8: out.into_raw(),
    })
}

pub fn crop_rgba8_anchor_buffer(
    rgba8: &[u8],
    src_width: u32,
    src_height: u32,
    anchor: CropAnchor,
    width: u32,
    height: u32,
) -> Result<EditedRgba8, String> {
    let img = rgba8_buf_to_image(rgba8, src_width, src_height)?;
    let out = crop_rgba8_anchor(&img, anchor, width, height)?;
    let (w, h) = out.dimensions();
    Ok(EditedRgba8 {
        width: w,
        height: h,
        rgba8: out.into_raw(),
    })
}

pub fn resize_rgba8_fit_buffer(
    rgba8: &[u8],
    src_width: u32,
    src_height: u32,
    max_width: u32,
    max_height: u32,
    resample: EditResample,
) -> Result<EditedRgba8, String> {
    let img = rgba8_buf_to_image(rgba8, src_width, src_height)?;
    let out = resize_rgba8_fit(&img, max_width, max_height, resample);
    let (w, h) = out.dimensions();
    Ok(EditedRgba8 {
        width: w,
        height: h,
        rgba8: out.into_raw(),
    })
}

pub fn resize_rgba8_pad_buffer(
    rgba8: &[u8],
    src_width: u32,
    src_height: u32,
    target_width: u32,
    target_height: u32,
    resample: EditResample,
    fill_rgba: [u8; 4],
) -> Result<EditedRgba8, String> {
    let img = rgba8_buf_to_image(rgba8, src_width, src_height)?;
    let out = resize_rgba8_pad(&img, target_width, target_height, resample, fill_rgba);
    let (w, h) = out.dimensions();
    Ok(EditedRgba8 {
        width: w,
        height: h,
        rgba8: out.into_raw(),
    })
}

/// Scale `image` uniformly to fit inside `max_width × max_height` while preserving aspect ratio.
pub fn resize_rgba8_fit(
    image: &RgbaImage,
    max_width: u32,
    max_height: u32,
    resample: EditResample,
) -> RgbaImage {
    let max_w = max_width.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
    let max_h = max_height.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
    let (src_w, src_h) = (image.width().max(1), image.height().max(1));
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let out_w = ((src_w as f64 * scale).round() as u32).clamp(1, max_w);
    let out_h = ((src_h as f64 * scale).round() as u32).clamp(1, max_h);
    imageops::resize(image, out_w, out_h, resample.filter())
}

/// Scale `image` uniformly to fit inside `target_width × target_height` **without distorting
/// aspect ratio**, center it on an exact `target_width × target_height` canvas, and fill any
/// remaining margins with `fill_rgba` (alpha-compositing semi-transparent edges cleanly).
pub fn resize_rgba8_pad(
    image: &RgbaImage,
    target_width: u32,
    target_height: u32,
    resample: EditResample,
    fill_rgba: [u8; 4],
) -> RgbaImage {
    let tw = target_width.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
    let th = target_height.clamp(MIN_RESIZE_EDGE_PX, MAX_RESIZE_EDGE_PX);
    let fitted = resize_rgba8_fit(image, tw, th, resample);
    let (fw, fh) = (fitted.width(), fitted.height());
    let mut canvas = RgbaImage::from_pixel(tw, th, image::Rgba(fill_rgba));
    let ox = ((tw.saturating_sub(fw)) / 2) as i64;
    let oy = ((th.saturating_sub(fh)) / 2) as i64;
    if fill_rgba[3] == 0 {
        imageops::replace(&mut canvas, &fitted, ox, oy);
    } else {
        imageops::overlay(&mut canvas, &fitted, ox, oy);
    }
    canvas
}

/// Raster formats supported for safe decode → transform → re-encode batch write-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritableRasterFormat {
    Png,
    Jpeg,
    Webp,
    Bmp,
    Tiff,
    Tga,
    Qoi,
    Ico,
    Pnm,
    Hdr,
    Exr,
    Farbfeld,
}

impl WritableRasterFormat {
    /// Canonical extension string accepted by [`crate::encode_image_rgba8_with_options`].
    pub const fn encoder_ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Tga => "tga",
            Self::Qoi => "qoi",
            Self::Ico => "ico",
            Self::Pnm => "ppm",
            Self::Hdr => "hdr",
            Self::Exr => "exr",
            Self::Farbfeld => "ff",
        }
    }

    pub const fn supports_alpha(self) -> bool {
        matches!(
            self,
            Self::Png
                | Self::Webp
                | Self::Tiff
                | Self::Tga
                | Self::Qoi
                | Self::Ico
                | Self::Exr
                | Self::Farbfeld
        )
    }
}

/// Detect whether `path`'s extension is a writable raster format eligible for pixel batch ops.
///
/// Rejects containers (`.cbz`, `.zip`, `.pdf`), vector/layered/read-only formats (`.svg`, `.psd`,
/// `.ora`, Camera RAW, `.heic`, `.avif`, `.jxl`), and `.gif` (animated/palette format).
pub fn detect_writable_raster_format(path: &std::path::Path) -> Option<WritableRasterFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(WritableRasterFormat::Png),
        "jpg" | "jpeg" | "jpe" => Some(WritableRasterFormat::Jpeg),
        "webp" => Some(WritableRasterFormat::Webp),
        "bmp" | "dib" => Some(WritableRasterFormat::Bmp),
        "tif" | "tiff" => Some(WritableRasterFormat::Tiff),
        "tga" => Some(WritableRasterFormat::Tga),
        "qoi" => Some(WritableRasterFormat::Qoi),
        "ico" => Some(WritableRasterFormat::Ico),
        "pnm" | "ppm" | "pgm" | "pbm" | "pam" => Some(WritableRasterFormat::Pnm),
        "hdr" => Some(WritableRasterFormat::Hdr),
        "exr" => Some(WritableRasterFormat::Exr),
        "ff" | "farbfeld" => Some(WritableRasterFormat::Farbfeld),
        _ => None,
    }
}

/// Fast header sniff to detect animated multi-frame WebP (`ANIM` chunk inside `RIFF....WEBP`).
pub fn is_animated_webp_file(path: &std::path::Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    let slice = &buf[..n];
    if slice.len() < 12 || &slice[0..4] != b"RIFF" || &slice[8..12] != b"WEBP" {
        return false;
    }
    // Check VP8X animation flag (bit 1 of byte 20) or explicit `ANIM` chunk header.
    if slice.len() >= 21 && &slice[12..16] == b"VP8X" && (slice[20] & 0x02) != 0 {
        return true;
    }
    slice.windows(4).any(|w| w == b"ANIM")
}

impl EditTransform {
    /// Label for the history list (percentages stay readable at any zoom).
    pub fn history_label(&self) -> String {
        match self {
            Self::Crop {
                x,
                y,
                width,
                height,
            } => format!(
                "Crop {:.0}×{:.0}% @ {:.2},{:.2}",
                width * 100.0,
                height * 100.0,
                x,
                y
            ),
            other => other.label(),
        }
    }
}

// ---------------------------------------------------------------------------
// PDF writer
// ---------------------------------------------------------------------------

/// One page of a generated PDF.
#[derive(Debug, Clone, Copy)]
pub struct PdfPage<'a> {
    /// Page pixel dimensions.
    pub width: u32,
    pub height: u32,
    /// Straight RGBA8 pixels (`width * height * 4`). Alpha is dropped.
    pub rgba8: &'a [u8],
}

/// Where the PDF image page should map inside the page box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPageLayout {
    /// Physical page size in PDF points (`1 pt = 1/72 in`).
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    /// Margin in points on every side.
    pub margin_pt: f32,
    /// `true` keeps the image fully inside the printable box (`contain`), `false` stretches.
    pub preserve_aspect: bool,
}

impl Default for PdfPageLayout {
    fn default() -> Self {
        // A4 portrait in PDF points (210 × 297 mm).
        Self {
            page_width_pt: 595.28,
            page_height_pt: 841.89,
            margin_pt: 18.0,
            preserve_aspect: true,
        }
    }
}

impl PdfPageLayout {
    pub const A4: Self = Self {
        page_width_pt: 595.28,
        page_height_pt: 841.89,
        margin_pt: 18.0,
        preserve_aspect: true,
    };
    pub const LETTER: Self = Self {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margin_pt: 18.0,
        preserve_aspect: true,
    };
    /// Fit-to-image page: the page box tracks the image aspect at `page_width_pt`.
    pub const fn fit_to_image(page_width_pt: f32, margin_pt: f32) -> Self {
        Self {
            page_width_pt,
            page_height_pt: page_width_pt,
            margin_pt,
            preserve_aspect: true,
        }
    }

    /// Final page box + image destination rect for one image.
    pub fn resolve(self, image_w: u32, image_h: u32) -> (f32, f32, f32, f32, f32, f32) {
        let (image_w, image_h) = (image_w.max(1) as f32, image_h.max(1) as f32);
        let margin = self.margin_pt.max(0.0);
        let initial_box_w = (self.page_width_pt - margin * 2.0).max(1.0);
        let (page_w, page_h) = if self.page_height_pt <= 0.0 {
            // `fit_to_image` sentinel: derive height from the image aspect.
            let h = initial_box_w * (image_h / image_w) + margin * 2.0;
            (self.page_width_pt, h.max(1.0))
        } else {
            (self.page_width_pt.max(1.0), self.page_height_pt.max(1.0))
        };
        let (page_w, page_h) = (page_w.max(1.0), page_h.max(1.0));
        let box_w = (page_w - margin * 2.0).max(1.0);
        let box_h = (page_h - margin * 2.0).max(1.0);
        let (draw_w, draw_h) = if self.preserve_aspect {
            let scale = (box_w / image_w).min(box_h / image_h);
            (image_w * scale, image_h * scale)
        } else {
            (box_w, box_h)
        };
        let x = (page_w - draw_w) * 0.5;
        let y = (page_h - draw_h) * 0.5;
        (page_w, page_h, x, y, draw_w, draw_h)
    }
}

/// Encode one or more RGBA8 images into a PDF document (`1.4`, uncompressed image XObjects
/// wrapped in a `/FlateDecode` filter).
pub fn encode_rgba8_pdf(
    pages: &[PdfPage<'_>],
    layout: PdfPageLayout,
    title: Option<&str>,
) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("pdf export needs at least one page".to_owned());
    }

    const MAX_IMAGE_BYTES: usize = 512 * 1024 * 1024;
    let mut objects: Vec<Vec<u8>> = Vec::new();
    // 1 = Catalog, 2 = Pages, 3 = Info, then per page: Page, Contents, Image.
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(Vec::new()); // placeholder, filled once kids are known
    let info_idx = objects.len() + 1;
    objects.push(Vec::new()); // Info placeholder
    let mut kids: Vec<usize> = Vec::with_capacity(pages.len());
    let mut page_boxes: Vec<(f32, f32)> = Vec::with_capacity(pages.len());

    for page in pages {
        let expected = (page.width as usize)
            .checked_mul(page.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "pdf page dimensions overflow usize".to_owned())?;
        if page.rgba8.len() != expected {
            return Err(format!(
                "pdf page buffer is {} bytes but {}x{} needs {expected}",
                page.rgba8.len(),
                page.width,
                page.height
            ));
        }
        if expected > MAX_IMAGE_BYTES {
            return Err(format!(
                "pdf page {expected} bytes exceeds the {MAX_IMAGE_BYTES} byte export cap"
            ));
        }
        if page.width == 0
            || page.height == 0
            || page.width > MAX_PDF_EDGE_PX
            || page.height > MAX_PDF_EDGE_PX
        {
            return Err(format!(
                "pdf page {}x{} is outside 1..={MAX_PDF_EDGE_PX}",
                page.width, page.height
            ));
        }

        let (page_w, page_h, x, y, draw_w, draw_h) = layout.resolve(page.width, page.height);
        page_boxes.push((page_w, page_h));

        let page_idx = objects.len() + 1;
        let content_idx = page_idx + 1;
        let image_idx = page_idx + 2;
        kids.push(page_idx);

        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.3} {page_h:.3}] \
                 /Resources << /XObject << /Im0 {image_idx} 0 R >> >> /Contents {content_idx} 0 R >>"
            )
            .into_bytes(),
        );

        let content = format!("q\n{draw_w:.4} 0 0 {draw_h:.4} {x:.4} {y:.4} cm\n/Im0 Do\nQ\n");
        let mut content_obj = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        content_obj.extend_from_slice(content.as_bytes());
        content_obj.extend_from_slice(b"endstream");
        objects.push(content_obj);

        // PDF image XObjects are bottom-up, so flip rows while dropping alpha.
        let pixel_count = (page.width as usize) * (page.height as usize);
        let mut rgb = Vec::with_capacity(pixel_count * 3);
        for row in (0..page.height as usize).rev() {
            let start = row * page.width as usize * 4;
            let end = start + page.width as usize * 4;
            for px in page.rgba8[start..end].as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[..3]);
            }
        }
        let mut zlib = ZlibEncoder::new(Vec::with_capacity(rgb.len() / 4), Compression::fast());
        zlib.write_all(&rgb)
            .map_err(|e| format!("pdf image deflate failed: {e}"))?;
        let compressed = zlib
            .finish()
            .map_err(|e| format!("pdf image deflate failed: {e}"))?;
        let mut image_obj = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} \
             /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            page.width,
            page.height,
            compressed.len()
        )
        .into_bytes();
        image_obj.extend_from_slice(&compressed);
        image_obj.extend_from_slice(b"\nendstream");
        objects.push(image_obj);
    }

    let kids_refs = kids
        .iter()
        .map(|i| format!("{i} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    objects[1] = format!(
        "<< /Type /Pages /Kids [{kids_refs}] /Count {} >>",
        kids.len()
    )
    .into_bytes();
    let escaped_title = title
        .unwrap_or("Photon Viewer export")
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    objects[info_idx - 1] = format!(
        "<< /Title ({escaped_title}) /Producer (Photon Image Suite) /Creator (Photon Viewer) >>"
    )
    .into_bytes();

    // Serialize with a cross-reference table.
    let mut out: Vec<u8> = Vec::with_capacity(1024 + objects.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets: Vec<usize> = Vec::with_capacity(objects.len());
    for (idx, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info {info_idx} 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&[
                    ((x * 255) / w.max(1)) as u8,
                    ((y * 255) / h.max(1)) as u8,
                    64,
                    255,
                ]);
            }
        }
        out
    }

    #[test]
    fn edit_steps_compare_structurally() {
        assert_eq!(
            EditTransform::Resize {
                width: 8,
                height: 8,
                resample: EditResample::Nearest
            },
            EditTransform::Resize {
                width: 8,
                height: 8,
                resample: EditResample::Nearest
            }
        );
        assert!(EditTransform::Rotate { quarters: 2 }.slug() == "rotate:2");
    }

    #[test]
    fn rotates_flips_crops_and_resizes_in_order() {
        let (w, h) = (8u32, 4u32);
        let px = gradient(w, h);

        let rotated = apply_edits(w, h, &px, &[EditTransform::Rotate { quarters: 1 }]).unwrap();
        assert_eq!((rotated.width, rotated.height), (4, 8));

        let cropped = apply_edits(
            w,
            h,
            &px,
            &[EditTransform::Crop {
                x: 0.5,
                y: 0.5,
                width: 0.5,
                height: 0.5,
            }],
        )
        .unwrap();
        assert_eq!((cropped.width, cropped.height), (4, 2));

        let resized = apply_edits(
            w,
            h,
            &px,
            &[EditTransform::Resize {
                width: 16,
                height: 16,
                resample: EditResample::Nearest,
            }],
        )
        .unwrap();
        assert_eq!((resized.width, resized.height), (16, 16));
        assert_eq!(resized.rgba8.len(), 16 * 16 * 4);

        // Order matters: flip then rotate differs from rotate then flip.
        let a = apply_edits(
            w,
            h,
            &px,
            &[
                EditTransform::FlipHorizontal,
                EditTransform::Rotate { quarters: 1 },
            ],
        )
        .unwrap();
        let b = apply_edits(
            w,
            h,
            &px,
            &[
                EditTransform::Rotate { quarters: 1 },
                EditTransform::FlipHorizontal,
            ],
        )
        .unwrap();
        assert_ne!(a, b);
        assert_eq!((a.width, a.height), (4, 8));
    }

    #[test]
    fn rejects_mismatched_buffers_and_skips_noops() {
        assert!(apply_edits(4, 4, &[0u8; 8], &[]).is_err());
        let px = gradient(4, 4);
        let same = apply_edits(4, 4, &px, &[EditTransform::Rotate { quarters: 0 }]).unwrap();
        assert_eq!(same.rgba8, px);
    }

    #[test]
    fn crop_and_resize_clamp_into_range() {
        let crop = EditTransform::Crop {
            x: 0.9,
            y: 0.9,
            width: 5.0,
            height: 5.0,
        };
        let Some(EditTransform::Crop {
            x,
            y,
            width,
            height,
        }) = crop.sanitized()
        else {
            panic!("crop should survive sanitization");
        };
        assert!(x <= 1.0 && y <= 1.0 && width <= 1.0 && height <= 1.0);
        let resize = EditTransform::Resize {
            width: 0,
            height: 99_999,
            resample: EditResample::Lanczos3,
        };
        let Some(EditTransform::Resize { width, height, .. }) = resize.sanitized() else {
            panic!("resize should survive sanitization");
        };
        assert_eq!(width, MIN_RESIZE_EDGE_PX);
        assert_eq!(height, MAX_RESIZE_EDGE_PX);
    }

    #[test]
    fn pdf_writer_has_valid_structure_and_multiple_pages() {
        let a = gradient(32, 16);
        let b = gradient(16, 32);
        let pdf = encode_rgba8_pdf(
            &[
                PdfPage {
                    width: 32,
                    height: 16,
                    rgba8: &a,
                },
                PdfPage {
                    width: 16,
                    height: 32,
                    rgba8: &b,
                },
            ],
            PdfPageLayout::A4,
            Some("Test (export)"),
        )
        .unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(text.contains("/Type /Pages /Kids [4 0 R 7 0 R] /Count 2"));
        assert!(text.contains("/Filter /FlateDecode"));
        assert!(text.contains("startxref"));
        assert!(text.trim_end().ends_with("%%EOF"));
        // xref offset must point exactly at the `xref` keyword.
        let startxref = text
            .rsplit("startxref\n")
            .next()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .parse::<usize>()
            .unwrap();
        assert_eq!(&pdf[startxref..startxref + 4], b"xref");
        assert!(encode_rgba8_pdf(&[], PdfPageLayout::A4, None).is_err());
    }

    #[test]
    fn pdf_layout_keeps_aspect_ratio_inside_margin() {
        let (pw, ph, x, y, dw, dh) = PdfPageLayout::A4.resolve(1000, 500);
        assert!((pw - 595.28).abs() < 0.01 && (ph - 841.89).abs() < 0.01);
        assert!((dw / dh - 2.0).abs() < 0.001);
        assert!(x > 0.0 && y > 0.0 && dw <= pw);
        // A tall image is limited by the page height instead.
        let (_, _, _, _, dw2, dh2) = PdfPageLayout::A4.resolve(500, 4000);
        assert!(dh2 <= ph);
        assert!((dw2 / dh2 - 500.0 / 4000.0).abs() < 0.001);
    }

    #[test]
    fn crop_pixels_and_all_nine_anchors_extract_exact_regions() {
        let mut img = RgbaImage::new(10, 8);
        for y in 0..8 {
            for x in 0..10 {
                img.put_pixel(x, y, image::Rgba([x as u8, y as u8, 0, 255]));
            }
        }
        let px = crop_rgba8_pixels(&img, 3, 2, 4, 3).unwrap();
        assert_eq!(px.dimensions(), (4, 3));
        assert_eq!(px.get_pixel(0, 0).0, [3, 2, 0, 255]);
        assert!(crop_rgba8_pixels(&img, 10, 0, 2, 2).is_err());

        let tl = crop_rgba8_anchor(&img, CropAnchor::TopLeft, 4, 4).unwrap();
        assert_eq!(tl.get_pixel(0, 0).0, [0, 0, 0, 255]);
        let ctr = crop_rgba8_anchor(&img, CropAnchor::Center, 4, 4).unwrap();
        assert_eq!(ctr.get_pixel(0, 0).0, [3, 2, 0, 255]);
        let br = crop_rgba8_anchor(&img, CropAnchor::BottomRight, 4, 4).unwrap();
        assert_eq!(br.get_pixel(0, 0).0, [6, 4, 0, 255]);
    }

    #[test]
    fn resize_pad_preserves_aspect_and_fills_margins() {
        let src = RgbaImage::from_pixel(20, 10, image::Rgba([200, 50, 20, 255]));
        let padded = resize_rgba8_pad(&src, 20, 20, EditResample::Nearest, [10, 20, 30, 255]);
        assert_eq!(padded.dimensions(), (20, 20));
        // Top & bottom 5px bars are fill color; middle 10px band is source color.
        assert_eq!(padded.get_pixel(10, 0).0, [10, 20, 30, 255]);
        assert_eq!(padded.get_pixel(10, 19).0, [10, 20, 30, 255]);
        assert_eq!(padded.get_pixel(10, 10).0, [200, 50, 20, 255]);
    }

    #[test]
    fn writable_raster_format_filters_supported_vs_readonly() {
        use std::path::Path;
        assert_eq!(
            detect_writable_raster_format(Path::new("a.png")),
            Some(WritableRasterFormat::Png)
        );
        assert_eq!(
            detect_writable_raster_format(Path::new("a.JPG")),
            Some(WritableRasterFormat::Jpeg)
        );
        assert_eq!(
            detect_writable_raster_format(Path::new("a.webp")),
            Some(WritableRasterFormat::Webp)
        );
        assert_eq!(detect_writable_raster_format(Path::new("a.svg")), None);
        assert_eq!(detect_writable_raster_format(Path::new("a.pdf")), None);
        assert_eq!(detect_writable_raster_format(Path::new("a.cbz")), None);
        assert_eq!(detect_writable_raster_format(Path::new("a.psd")), None);
        assert_eq!(detect_writable_raster_format(Path::new("a.gif")), None);
        assert_eq!(detect_writable_raster_format(Path::new("a.heic")), None);
    }
}
