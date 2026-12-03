//! Pure non-GUI multi-format image codec, EXIF orientation, and thumbnail component (`L2`).
//!
//! Designed so common formats (`PNG`, `JPEG`, `WebP`, `GIF`, `BMP`, `TIFF`, `QOI`, `TGA`, `ICO`,
//! `PNM`, `HDR`, `EXR`, `Farbfeld`, `DDS`, `AVIF`) decode in pure Rust with **0.00 ms** startup
//! cost, while `HEIC` / `HEIF` (`libheif.so.1`) and `JP2` load lazily on demand via `dlopen`
//! (`OnceLock`) ONLY when those formats are actually opened, alongside pure-Rust `JPEG XL`,
//! `SVG/SVGZ`, `PSD`, `CUR`, `ICNS`, and fast Camera `RAW` preview extraction.
//!
//! Zero framework (`fw-*`), app (`viewer-*`), or GUI (`egui`/`eframe`) dependencies.

pub mod color_adjust;
pub mod container;
pub mod edit;
pub mod extended;
pub mod lazy_ffi;
pub mod orientation;
pub mod thumb_cache;
pub mod thumbnail;
pub mod tiled;

use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;

use comp_open::VirtualEntryRef;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder, ImageFormat, ImageReader, Limits, RgbaImage};
use thiserror::Error;

pub use color_adjust::{ColorAdjustLut, ColorAdjustParams};
pub use container::enumerate_container_entries;
pub use edit::{
    CropAnchor, EditResample, EditTransform, EditedRgba8, MAX_PDF_EDGE_PX, MAX_RESIZE_EDGE_PX,
    MIN_EDIT_EDGE_PX, MIN_RESIZE_EDGE_PX, PdfPage, PdfPageLayout, WritableRasterFormat,
    apply_edits, crop_rgba8_anchor, crop_rgba8_anchor_buffer, crop_rgba8_normalized,
    crop_rgba8_pixels, crop_rgba8_pixels_buffer, detect_writable_raster_format, encode_rgba8_pdf,
    is_animated_webp_file, resize_rgba8, resize_rgba8_buffer, resize_rgba8_fit,
    resize_rgba8_fit_buffer, resize_rgba8_pad, resize_rgba8_pad_buffer,
};
pub use extended::{PsdLayerData, PsdStackData, decode_psd_stack, decode_psd_stack_bytes};
pub use orientation::{
    apply_exif_orientation, apply_exif_orientation_rgba, oriented_dimensions,
    parse_exif_orientation_bytes, probe_file_orientation, rotate_rgba8_quarters, transform_rgba8,
};
pub use thumb_cache::{NegativeThumbCache, ThumbKey, ThumbnailDiskCache, ThumbnailRamCache};
pub use thumbnail::{
    DecodedThumbnail, THUMBNAIL_BUCKETS_PX, decode_thumbnail, quantize_thumbnail_bucket,
};
pub use tiled::{
    MipLevel, OverviewAccumulator, PaddedTileRgba, TILE_CONTENT_PX, TILE_GUARD_PX, TILE_SIZE_PX,
    build_mip_pyramid, downsample_2x_rgba8, extract_padded_tile_rgba8, stream_bytes_overview,
    stream_file_overview, stream_png_overview,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    pub max_file_bytes: u64,
    pub max_dimension: u32,
    pub max_pixels: u64,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 256 * 1024 * 1024, // 256 MiB
            max_dimension: 32_768,
            max_pixels: 300_000_000, // 300 MP
        }
    }
}

/// Separates safety limits from RAM decode budget vs single-texture GPU thresholds so huge images
/// automatically switch to `TiledLod` or `StreamedOverview` instead of crashing OpenGL or OOMing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeBudget {
    pub limits: DecodeLimits,
    /// Maximum uncompressed full-resolution RGBA8 decode buffer allowed in RAM (`512 MiB` default).
    pub ram_budget_bytes: u64,
    /// Images wider/taller than this edge (`min(GL_MAX_TEXTURE_SIZE, 4096)`) use `TiledLod`.
    pub single_tex_max_edge: u32,
    /// Images whose RGBA8 footprint exceeds this threshold (`64 MiB`) use `TiledLod`.
    pub single_tex_max_bytes: u64,
    /// Base overview maximum edge (`<= 2048 px`) rendered underneath LOD tiles and during streaming.
    pub overview_max_edge: u32,
}

impl Default for DecodeBudget {
    fn default() -> Self {
        Self {
            limits: DecodeLimits::default(),
            ram_budget_bytes: 512 * 1024 * 1024,
            single_tex_max_edge: 4096,
            single_tex_max_bytes: 64 * 1024 * 1024,
            overview_max_edge: 2048,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormatKind {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Tiff,
    Heic,
    Heif,
    Avif,
    Jxl,
    Jp2,
    Svg,
    Psd,
    Qoi,
    Tga,
    Ico,
    Cur,
    Icns,
    Pnm,
    Exr,
    Hdr,
    Farbfeld,
    Dds,
    Raw,
    Pdf,
}

impl ImageFormatKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Heic => "heic",
            Self::Heif => "heif",
            Self::Avif => "avif",
            Self::Jxl => "jxl",
            Self::Jp2 => "jp2",
            Self::Svg => "svg",
            Self::Psd => "psd",
            Self::Qoi => "qoi",
            Self::Tga => "tga",
            Self::Ico => "ico",
            Self::Cur => "cur",
            Self::Icns => "icns",
            Self::Pnm => "pnm",
            Self::Exr => "exr",
            Self::Hdr => "hdr",
            Self::Farbfeld => "ff",
            Self::Dds => "dds",
            Self::Raw => "raw",
            Self::Pdf => "pdf",
        }
    }

    pub fn from_image_format(fmt: ImageFormat) -> Option<Self> {
        match fmt {
            ImageFormat::Png => Some(Self::Png),
            ImageFormat::Jpeg => Some(Self::Jpeg),
            ImageFormat::WebP => Some(Self::Webp),
            ImageFormat::Gif => Some(Self::Gif),
            ImageFormat::Bmp => Some(Self::Bmp),
            ImageFormat::Tiff => Some(Self::Tiff),
            ImageFormat::Avif => Some(Self::Avif),
            ImageFormat::Qoi => Some(Self::Qoi),
            ImageFormat::Tga => Some(Self::Tga),
            ImageFormat::Ico => Some(Self::Ico),
            ImageFormat::Pnm => Some(Self::Pnm),
            ImageFormat::OpenExr => Some(Self::Exr),
            ImageFormat::Hdr => Some(Self::Hdr),
            ImageFormat::Farbfeld => Some(Self::Farbfeld),
            ImageFormat::Dds => Some(Self::Dds),
            _ => None,
        }
    }

    pub fn detect_from_header_or_ext(hdr: &[u8], path: &Path) -> Option<Self> {
        // 1. Check ISO-BMFF `ftyp` brands first (`heic`, `heif`, `avif`, `cr3`)
        if hdr.len() >= 12 && &hdr[4..8] == b"ftyp" {
            match &hdr[8..12] {
                b"heic" | b"heix" | b"heim" | b"heis" => return Some(Self::Heic),
                b"mif1" | b"msf1" | b"hevc" | b"hevx" => {
                    let is_heic_ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("heic"));
                    return Some(if is_heic_ext { Self::Heic } else { Self::Heif });
                }
                b"avif" | b"avis" | b"MA1B" | b"MA1A" => return Some(Self::Avif),
                b"crx " => return Some(Self::Raw),
                _ => {}
            }
        }
        if hdr.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Some(Self::Png);
        }
        if hdr.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(Self::Jpeg);
        }
        if hdr.len() >= 12 && &hdr[0..4] == b"RIFF" && &hdr[8..12] == b"WEBP" {
            return Some(Self::Webp);
        }
        if hdr.starts_with(b"GIF87a") || hdr.starts_with(b"GIF89a") {
            return Some(Self::Gif);
        }
        if hdr.starts_with(b"BM") {
            return Some(Self::Bmp);
        }
        if hdr.starts_with(b"qoif") {
            return Some(Self::Qoi);
        }
        if hdr.starts_with(b"\x76\x2f\x31\x01") {
            return Some(Self::Exr);
        }
        if hdr.starts_with(b"#?RADIANCE") || hdr.starts_with(b"#?RGBE") {
            return Some(Self::Hdr);
        }
        if hdr.starts_with(b"farbfeld") {
            return Some(Self::Farbfeld);
        }
        if hdr.starts_with(b"DDS ") {
            return Some(Self::Dds);
        }
        if hdr.starts_with(b"8BPS") {
            return Some(Self::Psd);
        }
        if hdr.starts_with(b"icns") {
            return Some(Self::Icns);
        }
        if hdr.starts_with(&[0x00, 0x00, 0x02, 0x00]) {
            return Some(Self::Cur);
        }
        if hdr.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
            return Some(Self::Ico);
        }
        if hdr.starts_with(&[0xFF, 0x0A])
            || hdr.starts_with(b"\x00\x00\x00\x0cJXL \x0d\x0a\x87\x0a")
        {
            return Some(Self::Jxl);
        }
        if hdr.starts_with(b"\x00\x00\x00\x0cjP  \x0d\x0a\x87\x0a")
            || hdr.starts_with(&[0xFF, 0x4F, 0xFF, 0x51])
        {
            return Some(Self::Jp2);
        }

        // Check extension before generic TIFF header (`II*\0`) because DSLR RAW files (`.dng`, `.cr2`, `.nef`, `.arw`)
        // use TIFF headers!
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let lower = ext.to_ascii_lowercase();
            match lower.as_str() {
                "dng" | "cr2" | "cr3" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf" | "orf"
                | "rw2" | "pef" | "erf" | "kdc" | "dcr" | "mos" | "mef" | "iiq" | "3fr" | "fff"
                | "srw" | "rwl" | "raw" => return Some(Self::Raw),
                "svg" | "svgz" => return Some(Self::Svg),
                "heic" => return Some(Self::Heic),
                "heif" | "hif" => return Some(Self::Heif),
                "avif" => return Some(Self::Avif),
                "jxl" => return Some(Self::Jxl),
                "jp2" | "j2k" | "jpx" | "jpf" => return Some(Self::Jp2),
                "psd" => return Some(Self::Psd),
                "tga" => return Some(Self::Tga),
                "pnm" | "ppm" | "pgm" | "pbm" | "pam" => return Some(Self::Pnm),
                "tif" | "tiff" => return Some(Self::Tiff),
                "png" | "apng" => return Some(Self::Png),
                "jpg" | "jpeg" | "jpe" | "jfif" => return Some(Self::Jpeg),
                "webp" => return Some(Self::Webp),
                "gif" => return Some(Self::Gif),
                "bmp" | "dib" => return Some(Self::Bmp),
                "qoi" => return Some(Self::Qoi),
                "ico" => return Some(Self::Ico),
                "cur" => return Some(Self::Cur),
                "icns" => return Some(Self::Icns),
                "exr" => return Some(Self::Exr),
                "hdr" => return Some(Self::Hdr),
                "ff" => return Some(Self::Farbfeld),
                "dds" => return Some(Self::Dds),
                _ => {}
            }
        }

        if hdr.starts_with(b"II\x2a\x00") || hdr.starts_with(b"MM\x00\x2a") {
            return Some(Self::Tiff);
        }
        None
    }

    pub const fn to_image_crate_format(self) -> Option<ImageFormat> {
        match self {
            Self::Png => Some(ImageFormat::Png),
            Self::Jpeg => Some(ImageFormat::Jpeg),
            Self::Webp => Some(ImageFormat::WebP),
            Self::Gif => Some(ImageFormat::Gif),
            Self::Bmp => Some(ImageFormat::Bmp),
            Self::Tiff => Some(ImageFormat::Tiff),
            Self::Avif => Some(ImageFormat::Avif),
            Self::Qoi => Some(ImageFormat::Qoi),
            Self::Tga => Some(ImageFormat::Tga),
            Self::Ico => Some(ImageFormat::Ico),
            Self::Pnm => Some(ImageFormat::Pnm),
            Self::Exr => Some(ImageFormat::OpenExr),
            Self::Hdr => Some(ImageFormat::Hdr),
            Self::Farbfeld => Some(ImageFormat::Farbfeld),
            Self::Dds => Some(ImageFormat::Dds),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMetadata {
    pub width: u32,
    pub height: u32,
    pub format: ImageFormatKind,
    pub file_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub overview_width: u32,
    pub overview_height: u32,
    pub orientation: u8,
    pub format: ImageFormatKind,
    pub file_bytes: u64,
    /// Full RGBA8 pixels for Tier 1 (`SingleTexture`) OR base overview (`<= 2048 px`) for
    /// Tier 2 (`TiledLod`) / Tier 3 (`StreamedOverview`).
    pub rgba8: Arc<Vec<u8>>,
    /// Multi-resolution mip pyramid `[0..=K]` present ONLY for Tier 2 (`TiledLod`) large images.
    pub pyramid: Option<Arc<Vec<MipLevel>>>,
    /// True when Tier 3 (`StreamedOverview`) downsampled a >RAM-budget image scanline-by-scanline.
    pub is_streamed_overview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ImageCodecError {
    #[error("file not found: {0}")]
    NotFound(String),
    #[error("I/O error reading {path}: {reason}")]
    Io { path: String, reason: String },
    #[error("file size {actual} bytes exceeds limit of {limit} bytes")]
    FileTooLarge { actual: u64, limit: u64 },
    #[error("unsupported image format: {0}")]
    UnsupportedFormat(String),
    #[error(
        "image dimensions {width}x{height} exceed limits (max_dimension={max_dimension}, max_pixels={max_pixels})"
    )]
    DimensionsExceeded {
        width: u32,
        height: u32,
        max_dimension: u32,
        max_pixels: u64,
    },
    #[error(
        "image {width}x{height} requires {required_mib} MiB RGBA8 which exceeds RAM decode budget ({budget_mib} MiB) without streaming support"
    )]
    RamBudgetExceeded {
        width: u32,
        height: u32,
        required_mib: u64,
        budget_mib: u64,
    },
    #[error("corrupt or undecodable image: {0}")]
    CorruptImage(String),
    #[error("image encode failed: {0}")]
    EncodeFailed(String),
}

impl ImageCodecError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "file_not_found",
            Self::Io { .. } => "io_error",
            Self::FileTooLarge { .. } => "file_too_large",
            Self::UnsupportedFormat(_) => "unsupported_format",
            Self::DimensionsExceeded { .. } => "dimensions_exceeded",
            Self::RamBudgetExceeded { .. } => "ram_budget_exceeded",
            Self::CorruptImage(_) => "corrupt_image",
            Self::EncodeFailed(_) => "encode_failed",
        }
    }
}

pub(crate) fn check_dimensions(
    width: u32,
    height: u32,
    limits: &DecodeLimits,
) -> Result<(), ImageCodecError> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > limits.max_dimension
        || height > limits.max_dimension
        || pixels > limits.max_pixels
    {
        return Err(ImageCodecError::DimensionsExceeded {
            width,
            height,
            max_dimension: limits.max_dimension,
            max_pixels: limits.max_pixels,
        });
    }
    Ok(())
}

fn stat_and_sniff_header(
    path: &Path,
    limits: &DecodeLimits,
) -> Result<(u64, ImageFormatKind), ImageCodecError> {
    let meta = fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ImageCodecError::NotFound(path.display().to_string())
        } else {
            ImageCodecError::Io {
                path: path.display().to_string(),
                reason: e.to_string(),
            }
        }
    })?;
    if !meta.is_file() {
        return Err(ImageCodecError::Io {
            path: path.display().to_string(),
            reason: "path is not a regular file".to_owned(),
        });
    }
    let file_bytes = meta.len();
    if file_bytes > limits.max_file_bytes {
        return Err(ImageCodecError::FileTooLarge {
            actual: file_bytes,
            limit: limits.max_file_bytes,
        });
    }

    let mut hdr = [0u8; 64];
    let mut f = fs::File::open(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    let n = f.read(&mut hdr).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;

    let Some(format) = ImageFormatKind::detect_from_header_or_ext(&hdr[..n], path) else {
        return Err(ImageCodecError::UnsupportedFormat(
            path.extension()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned(),
        ));
    };
    Ok((file_bytes, format))
}

/// Probe image header dimensions and format without allocating full pixel buffers where supported.
/// Supports normal filesystem images as well as `.cbz`/`.zip`/`photon-zip://` and `.pdf`/`photon-pdf://` entries.
pub fn probe_image(path: &Path, limits: &DecodeLimits) -> Result<ImageMetadata, ImageCodecError> {
    if let Some(vref) = VirtualEntryRef::parse(path) {
        return match vref {
            VirtualEntryRef::ZipEntry {
                archive_path,
                entry_index,
                entry_name,
            } => {
                let (file_bytes, bytes) = container::read_zip_entry_bytes(
                    &archive_path,
                    entry_index,
                    &entry_name,
                    limits,
                )?;
                probe_bytes_metadata(&bytes, Path::new(&entry_name), file_bytes, limits)
            }
            VirtualEntryRef::PdfPage {
                pdf_path,
                page_1based,
                ..
            } => {
                let file_bytes = fs::metadata(&pdf_path).map(|m| m.len()).unwrap_or(0);
                let [width, height] =
                    container::probe_pdf_page_dimensions(&pdf_path, page_1based, limits)?;
                Ok(ImageMetadata {
                    width,
                    height,
                    format: ImageFormatKind::Pdf,
                    file_bytes,
                })
            }
        };
    }

    let (file_bytes, format) = stat_and_sniff_header(path, limits)?;

    let (width, height) = match format {
        ImageFormatKind::Heic | ImageFormatKind::Heif => lazy_ffi::probe_heif_or_cli(path, limits)?,
        ImageFormatKind::Jp2 => {
            let rgba = lazy_ffi::decode_via_external_cli(
                path,
                limits,
                &["opj_decompress", "ffmpeg", "magick"],
            )?;
            rgba.dimensions()
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Jxl => extended::probe_jxl(path, limits)?,
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Svg => {
            let is_gz = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
            extended::probe_svg(path, is_gz, limits)?
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Psd => extended::probe_psd(path, limits)?,
        ImageFormatKind::Cur => extended::decode_cur(path, limits)?.dimensions(),
        ImageFormatKind::Icns => extended::decode_icns(path, limits)?.dimensions(),
        ImageFormatKind::Raw => extended::decode_camera_raw_fast(path, limits)?.dimensions(),
        _ => {
            let Some(img_fmt) = format.to_image_crate_format() else {
                return Err(ImageCodecError::UnsupportedFormat(
                    format.as_str().to_owned(),
                ));
            };
            let file = fs::File::open(path).map_err(|e| ImageCodecError::Io {
                path: path.display().to_string(),
                reason: e.to_string(),
            })?;
            let reader = ImageReader::with_format(std::io::BufReader::new(file), img_fmt);
            match reader.into_dimensions() {
                Ok(dims) => {
                    check_dimensions(dims.0, dims.1, limits)?;
                    dims
                }
                Err(e) if format == ImageFormatKind::Avif => {
                    lazy_ffi::probe_heif_or_cli(path, limits)
                        .map_err(|_| ImageCodecError::CorruptImage(e.to_string()))?
                }
                Err(e) => return Err(ImageCodecError::CorruptImage(e.to_string())),
            }
        }
    };

    Ok(ImageMetadata {
        width,
        height,
        format,
        file_bytes,
    })
}

pub(crate) fn probe_bytes_metadata(
    bytes: &[u8],
    name_hint: &Path,
    file_bytes: u64,
    limits: &DecodeLimits,
) -> Result<ImageMetadata, ImageCodecError> {
    let hdr_len = bytes.len().min(64);
    let Some(format) = ImageFormatKind::detect_from_header_or_ext(&bytes[..hdr_len], name_hint)
    else {
        return Err(ImageCodecError::UnsupportedFormat(
            name_hint
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned(),
        ));
    };

    let (width, height) = match format {
        ImageFormatKind::Heic | ImageFormatKind::Heif => lazy_ffi::probe_heif_bytes(bytes, limits)
            .transpose()?
            .ok_or_else(|| ImageCodecError::UnsupportedFormat("heic".to_owned()))?,
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Jxl => extended::probe_jxl_bytes(bytes, limits)?,
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Svg => {
            let is_gz = name_hint
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
            extended::probe_svg_bytes(bytes, is_gz, limits)?
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Psd => extended::probe_psd_bytes(bytes, limits)?,
        ImageFormatKind::Cur => extended::decode_cur_bytes(bytes, limits)?.dimensions(),
        ImageFormatKind::Icns => extended::decode_icns_bytes(bytes, limits)?.dimensions(),
        ImageFormatKind::Raw => extended::decode_camera_raw_bytes(bytes, limits)?.dimensions(),
        _ => {
            let Some(img_fmt) = format.to_image_crate_format() else {
                return Err(ImageCodecError::UnsupportedFormat(
                    format.as_str().to_owned(),
                ));
            };
            let reader = ImageReader::with_format(Cursor::new(bytes), img_fmt);
            match reader.into_dimensions() {
                Ok(dims) => {
                    check_dimensions(dims.0, dims.1, limits)?;
                    dims
                }
                Err(e) if format == ImageFormatKind::Avif => {
                    lazy_ffi::probe_heif_bytes(bytes, limits)
                        .transpose()
                        .map_err(|_| ImageCodecError::CorruptImage(e.to_string()))?
                        .ok_or_else(|| ImageCodecError::CorruptImage(e.to_string()))?
                }
                Err(e) => return Err(ImageCodecError::CorruptImage(e.to_string())),
            }
        }
    };

    Ok(ImageMetadata {
        width,
        height,
        format,
        file_bytes,
    })
}

/// Probe image header dimensions cleanly adjusted for EXIF orientation (`5..=8` transpose)
/// in `< 1 ms` without decoding pixel buffers.
pub fn probe_oriented_dimensions(
    path: &Path,
    limits: &DecodeLimits,
    auto_orient: bool,
) -> Result<[u32; 2], ImageCodecError> {
    if let Some(VirtualEntryRef::ZipEntry {
        archive_path,
        entry_index,
        entry_name,
    }) = VirtualEntryRef::parse(path)
    {
        let (file_bytes, bytes) =
            container::read_zip_entry_bytes(&archive_path, entry_index, &entry_name, limits)?;
        let meta = probe_bytes_metadata(&bytes, Path::new(&entry_name), file_bytes, limits)?;
        if !auto_orient {
            return Ok([meta.width, meta.height]);
        }
        let orient = parse_exif_orientation_bytes(&bytes[..bytes.len().min(64 * 1024)]);
        let (ow, oh) = oriented_dimensions(meta.width, meta.height, orient);
        return Ok([ow, oh]);
    }
    if let Some(VirtualEntryRef::PdfPage {
        pdf_path,
        page_1based,
        ..
    }) = VirtualEntryRef::parse(path)
    {
        return container::probe_pdf_page_dimensions(&pdf_path, page_1based, limits);
    }

    let meta = probe_image(path, limits)?;
    if !auto_orient {
        return Ok([meta.width, meta.height]);
    }
    let orient = probe_file_orientation(path);
    let (ow, oh) = oriented_dimensions(meta.width, meta.height, orient);
    Ok([ow, oh])
}

/// Decode any supported image into tightly-packed RGBA8 bytes (with EXIF auto-orient enabled).
pub fn decode_rgba8(path: &Path, limits: &DecodeLimits) -> Result<DecodedImage, ImageCodecError> {
    decode_rgba8_with_options(path, limits, true)
}

/// Decode any supported image into tightly-packed RGBA8 bytes with configurable EXIF orientation.
pub fn decode_rgba8_with_options(
    path: &Path,
    limits: &DecodeLimits,
    auto_orient: bool,
) -> Result<DecodedImage, ImageCodecError> {
    let budget = DecodeBudget {
        limits: *limits,
        ..DecodeBudget::default()
    };
    decode_image_with_budget(path, &budget, auto_orient)
}

/// Decode an image honoring separate safety limits, RAM decode budget, and GPU single-texture edge:
/// - **Tier 1 (`SingleTexture`)**: fits `single_tex_max_edge` and `single_tex_max_bytes` -> zero pyramid work.
/// - **Tier 2 (`TiledLod`)**: exceeds GPU edge (`> 4096 px` or `GL_MAX_TEXTURE_SIZE`) or `64 MiB`, fits `ram_budget_bytes` -> builds compact Base Overview (`<= 2048 px`) + LOD pyramid levels `[0..=K]`.
/// - **Tier 3 (`StreamedOverview`)**: raw pixels exceed `ram_budget_bytes` -> streams overview across
///   PNG (8/16-bit), TIFF (striped/tiled), JPEG (libturbojpeg scaled), QOI, BMP, TGA, PNM, Farbfeld, and SVG/SVGZ instead of OOMing.
///
/// Also handles virtual `.cbz`/`.zip` (`photon-zip://`) and `.pdf` (`photon-pdf://`) entries transparently.
pub fn decode_image_with_budget(
    path: &Path,
    budget: &DecodeBudget,
    auto_orient: bool,
) -> Result<DecodedImage, ImageCodecError> {
    if let Some(vref) = VirtualEntryRef::parse(path) {
        return match vref {
            VirtualEntryRef::ZipEntry {
                archive_path,
                entry_index,
                entry_name,
            } => {
                let (file_bytes, bytes) = container::read_zip_entry_bytes(
                    &archive_path,
                    entry_index,
                    &entry_name,
                    &budget.limits,
                )?;
                decode_bytes_with_budget(
                    &bytes,
                    Path::new(&entry_name),
                    file_bytes,
                    budget,
                    auto_orient,
                )
            }
            VirtualEntryRef::PdfPage {
                pdf_path,
                page_1based,
                ..
            } => {
                let (file_bytes, rgba) =
                    container::render_pdf_page_rgba8(&pdf_path, page_1based, None, &budget.limits)?;
                Ok(finalize_decoded_image(
                    file_bytes,
                    ImageFormatKind::Pdf,
                    1,
                    rgba,
                    budget,
                ))
            }
        };
    }

    let (file_bytes, sniffed_format) = stat_and_sniff_header(path, &budget.limits)?;

    // Check header dimensions up front across cheap-probeable formats so >RAM-budget images stream instead of OOMing!
    if supports_cheap_dimension_probe(sniffed_format)
        && let Ok(meta) = probe_image(path, &budget.limits)
    {
        let raw_bytes = u64::from(meta.width)
            .saturating_mul(u64::from(meta.height))
            .saturating_mul(4);
        if raw_bytes > budget.ram_budget_bytes {
            if let Some((src_w, src_h, ov_img)) = stream_file_overview(
                path,
                sniffed_format,
                &budget.limits,
                budget.overview_max_edge,
                budget.ram_budget_bytes,
            )? {
                let orient = if auto_orient && supports_exif_orientation(sniffed_format) {
                    probe_file_orientation(path)
                } else {
                    1
                };
                let (ow, oh) = oriented_dimensions(src_w, src_h, orient);
                let oriented_ov = apply_exif_orientation_rgba(ov_img, orient);
                let (ov_w, ov_h) = oriented_ov.dimensions();
                return Ok(DecodedImage {
                    width: ow,
                    height: oh,
                    overview_width: ov_w,
                    overview_height: ov_h,
                    orientation: orient,
                    format: sniffed_format,
                    file_bytes,
                    rgba8: Arc::new(oriented_ov.into_raw()),
                    pyramid: None,
                    is_streamed_overview: true,
                });
            }
            return Err(ImageCodecError::RamBudgetExceeded {
                width: meta.width,
                height: meta.height,
                required_mib: raw_bytes.div_ceil(1024 * 1024),
                budget_mib: budget.ram_budget_bytes / (1024 * 1024),
            });
        }
    }

    let (file_bytes, format, orientation, rgba) =
        decode_to_rgba_image(path, &budget.limits, auto_orient, None)?;
    Ok(finalize_decoded_image(
        file_bytes,
        format,
        orientation,
        rgba,
        budget,
    ))
}

fn supports_cheap_dimension_probe(fmt: ImageFormatKind) -> bool {
    matches!(
        fmt,
        ImageFormatKind::Png
            | ImageFormatKind::Jpeg
            | ImageFormatKind::Tiff
            | ImageFormatKind::Webp
            | ImageFormatKind::Gif
            | ImageFormatKind::Bmp
            | ImageFormatKind::Qoi
            | ImageFormatKind::Tga
            | ImageFormatKind::Pnm
            | ImageFormatKind::Farbfeld
            | ImageFormatKind::Svg
            | ImageFormatKind::Psd
            | ImageFormatKind::Jxl
    )
}

fn supports_exif_orientation(fmt: ImageFormatKind) -> bool {
    matches!(
        fmt,
        ImageFormatKind::Jpeg
            | ImageFormatKind::Png
            | ImageFormatKind::Webp
            | ImageFormatKind::Tiff
    )
}

fn finalize_decoded_image(
    file_bytes: u64,
    format: ImageFormatKind,
    orientation: u8,
    rgba: RgbaImage,
    budget: &DecodeBudget,
) -> DecodedImage {
    let (width, height) = rgba.dimensions();
    let raw_bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    let base_rgba = Arc::new(rgba.into_raw());

    let needs_tiled = width > budget.single_tex_max_edge
        || height > budget.single_tex_max_edge
        || raw_bytes > budget.single_tex_max_bytes;

    if !needs_tiled {
        return DecodedImage {
            width,
            height,
            overview_width: width,
            overview_height: height,
            orientation,
            format,
            file_bytes,
            rgba8: base_rgba,
            pyramid: None,
            is_streamed_overview: false,
        };
    }

    let levels = build_mip_pyramid(width, height, base_rgba, budget.overview_max_edge);
    let overview = levels.last().expect("pyramid always has overview level");
    let overview_width = overview.width;
    let overview_height = overview.height;
    let overview_rgba = overview.rgba8.clone();

    DecodedImage {
        width,
        height,
        overview_width,
        overview_height,
        orientation,
        format,
        file_bytes,
        rgba8: overview_rgba,
        pyramid: Some(Arc::new(levels)),
        is_streamed_overview: false,
    }
}

pub(crate) fn decode_bytes_with_budget(
    bytes: &[u8],
    name_hint: &Path,
    file_bytes: u64,
    budget: &DecodeBudget,
    auto_orient: bool,
) -> Result<DecodedImage, ImageCodecError> {
    let meta = probe_bytes_metadata(bytes, name_hint, file_bytes, &budget.limits)?;
    let is_svgz = name_hint
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
    let raw_bytes = u64::from(meta.width)
        .saturating_mul(u64::from(meta.height))
        .saturating_mul(4);
    if raw_bytes > budget.ram_budget_bytes {
        if let Some((src_w, src_h, ov_img)) = stream_bytes_overview(
            bytes,
            meta.format,
            is_svgz,
            &budget.limits,
            budget.overview_max_edge,
            budget.ram_budget_bytes,
        )? {
            let orient = if auto_orient && supports_exif_orientation(meta.format) {
                parse_exif_orientation_bytes(&bytes[..bytes.len().min(64 * 1024)])
            } else {
                1
            };
            let (ow, oh) = oriented_dimensions(src_w, src_h, orient);
            let oriented_ov = apply_exif_orientation_rgba(ov_img, orient);
            let (ov_w, ov_h) = oriented_ov.dimensions();
            return Ok(DecodedImage {
                width: ow,
                height: oh,
                overview_width: ov_w,
                overview_height: ov_h,
                orientation: orient,
                format: meta.format,
                file_bytes,
                rgba8: Arc::new(oriented_ov.into_raw()),
                pyramid: None,
                is_streamed_overview: true,
            });
        }
        return Err(ImageCodecError::RamBudgetExceeded {
            width: meta.width,
            height: meta.height,
            required_mib: raw_bytes.div_ceil(1024 * 1024),
            budget_mib: budget.ram_budget_bytes / (1024 * 1024),
        });
    }

    let (format, orientation, rgba) =
        decode_bytes_to_rgba_image(bytes, name_hint, &budget.limits, auto_orient, None)?;
    Ok(finalize_decoded_image(
        file_bytes,
        format,
        orientation,
        rgba,
        budget,
    ))
}

pub(crate) fn decode_bytes_to_rgba_image(
    bytes: &[u8],
    name_hint: &Path,
    limits: &DecodeLimits,
    auto_orient: bool,
    max_edge_override: Option<u32>,
) -> Result<(ImageFormatKind, u8, RgbaImage), ImageCodecError> {
    let hdr_len = bytes.len().min(64);
    let Some(format) = ImageFormatKind::detect_from_header_or_ext(&bytes[..hdr_len], name_hint)
    else {
        return Err(ImageCodecError::UnsupportedFormat(
            name_hint
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_owned(),
        ));
    };

    match format {
        ImageFormatKind::Heic | ImageFormatKind::Heif => {
            let rgba = lazy_ffi::decode_heif_bytes(bytes, limits)
                .transpose()?
                .ok_or_else(|| ImageCodecError::UnsupportedFormat("heic".to_owned()))?;
            return Ok((format, 1, rgba));
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Jxl => {
            let rgba = extended::decode_jxl_bytes(bytes, limits)?;
            return Ok((format, 1, rgba));
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Svg => {
            let is_gz = name_hint
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
            let (_, _, rgba) = extended::decode_svg_bytes(bytes, is_gz, limits, max_edge_override)?;
            return Ok((format, 1, rgba));
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Psd => {
            let rgba = extended::decode_psd_bytes(bytes, limits)?;
            return Ok((format, 1, rgba));
        }
        ImageFormatKind::Cur => {
            return Ok((format, 1, extended::decode_cur_bytes(bytes, limits)?));
        }
        ImageFormatKind::Icns => {
            return Ok((format, 1, extended::decode_icns_bytes(bytes, limits)?));
        }
        ImageFormatKind::Raw => {
            return Ok((format, 1, extended::decode_camera_raw_bytes(bytes, limits)?));
        }
        _ => {}
    }

    let Some(img_fmt) = format.to_image_crate_format() else {
        return Err(ImageCodecError::UnsupportedFormat(
            format.as_str().to_owned(),
        ));
    };
    let orientation = if auto_orient && supports_exif_orientation(format) {
        parse_exif_orientation_bytes(&bytes[..bytes.len().min(64 * 1024)])
    } else {
        1
    };

    let mut img_limits = Limits::default();
    img_limits.max_image_width = Some(limits.max_dimension);
    img_limits.max_image_height = Some(limits.max_dimension);
    img_limits.max_alloc = Some(
        limits
            .max_pixels
            .saturating_mul(4)
            .saturating_add(2 * 1024 * 1024),
    );
    let mut reader = ImageReader::with_format(Cursor::new(bytes), img_fmt);
    reader.limits(img_limits);
    let decoded = match reader.decode() {
        Ok(img) => img,
        Err(e) if format == ImageFormatKind::Avif => {
            let rgba = lazy_ffi::decode_heif_bytes(bytes, limits)
                .transpose()
                .map_err(|_| ImageCodecError::CorruptImage(e.to_string()))?
                .ok_or_else(|| ImageCodecError::CorruptImage(e.to_string()))?;
            return Ok((format, 1, rgba));
        }
        Err(e) => return Err(ImageCodecError::CorruptImage(e.to_string())),
    };
    let rgba = apply_exif_orientation(decoded, orientation);
    Ok((format, orientation, rgba))
}

pub(crate) fn decode_to_rgba_image(
    path: &Path,
    limits: &DecodeLimits,
    auto_orient: bool,
    svg_max_edge: Option<u32>,
) -> Result<(u64, ImageFormatKind, u8, RgbaImage), ImageCodecError> {
    let (file_bytes, format) = stat_and_sniff_header(path, limits)?;

    match format {
        ImageFormatKind::Heic | ImageFormatKind::Heif => {
            // `libheif` applies HEIF `irot` / `imir` orientation transforms natively during decode.
            let rgba = lazy_ffi::decode_heif_or_cli(path, limits)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        ImageFormatKind::Jp2 => {
            let rgba = lazy_ffi::decode_via_external_cli(
                path,
                limits,
                &["opj_decompress", "ffmpeg", "magick"],
            )?;
            return Ok((file_bytes, format, 1, rgba));
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Jxl => {
            let rgba = extended::decode_jxl(path, limits)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Svg => {
            let is_gz = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
            let (_, _, rgba) = extended::decode_svg(path, is_gz, limits, svg_max_edge)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Psd => {
            let rgba = extended::decode_psd(path, limits)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        ImageFormatKind::Cur => {
            let rgba = extended::decode_cur(path, limits)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        ImageFormatKind::Icns => {
            let rgba = extended::decode_icns(path, limits)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        ImageFormatKind::Raw => {
            let rgba = extended::decode_camera_raw_fast(path, limits)?;
            return Ok((file_bytes, format, 1, rgba));
        }
        _ => {}
    }

    let Some(img_fmt) = format.to_image_crate_format() else {
        return Err(ImageCodecError::UnsupportedFormat(
            format.as_str().to_owned(),
        ));
    };

    let orientation = if auto_orient
        && matches!(
            format,
            ImageFormatKind::Jpeg
                | ImageFormatKind::Png
                | ImageFormatKind::Webp
                | ImageFormatKind::Tiff
        ) {
        probe_file_orientation(path)
    } else {
        1
    };

    let mut img_limits = Limits::default();
    img_limits.max_image_width = Some(limits.max_dimension);
    img_limits.max_image_height = Some(limits.max_dimension);
    img_limits.max_alloc = Some(
        limits
            .max_pixels
            .saturating_mul(4)
            .saturating_add(2 * 1024 * 1024),
    );

    let file = fs::File::open(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    let reader = ImageReader::with_format(std::io::BufReader::new(file), img_fmt);

    let (w0, h0) = match reader.into_dimensions() {
        Ok(dims) => dims,
        Err(e) if format == ImageFormatKind::Avif => {
            let rgba = lazy_ffi::decode_heif_or_cli(path, limits)
                .map_err(|_| ImageCodecError::CorruptImage(e.to_string()))?;
            return Ok((file_bytes, format, 1, rgba));
        }
        Err(e) => return Err(ImageCodecError::CorruptImage(e.to_string())),
    };
    check_dimensions(w0, h0, limits)?;

    let file2 = fs::File::open(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    let mut reader2 = ImageReader::with_format(std::io::BufReader::new(file2), img_fmt);
    reader2.limits(img_limits);

    let decoded = match reader2.decode() {
        Ok(img) => img,
        Err(e) if format == ImageFormatKind::Avif => {
            let rgba = lazy_ffi::decode_heif_or_cli(path, limits)
                .map_err(|_| ImageCodecError::CorruptImage(e.to_string()))?;
            return Ok((file_bytes, format, 1, rgba));
        }
        Err(e) => return Err(ImageCodecError::CorruptImage(e.to_string())),
    };

    let rgba = apply_exif_orientation(decoded, orientation);
    Ok((file_bytes, format, orientation, rgba))
}

/// Encode RGBA8 pixels to PNG bytes in memory (for off-GUI-thread screenshot output or fixtures).
pub fn encode_png_rgba8(width: u32, height: u32, rgba8: &[u8]) -> Result<Vec<u8>, ImageCodecError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ImageCodecError::EncodeFailed("image dimensions overflow".to_owned()))?;
    if rgba8.len() != expected {
        return Err(ImageCodecError::EncodeFailed(format!(
            "expected {expected} RGBA8 bytes for {width}x{height}, got {}",
            rgba8.len()
        )));
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(rgba8, width, height, ColorType::Rgba8.into())
        .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
    Ok(out)
}

/// Encode RGB8 pixels to JPEG bytes in memory (deterministic test fixture helper).
pub fn encode_jpeg_rgb8(
    width: u32,
    height: u32,
    rgb8: &[u8],
    quality: u8,
) -> Result<Vec<u8>, ImageCodecError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| ImageCodecError::EncodeFailed("image dimensions overflow".to_owned()))?;
    if rgb8.len() != expected {
        return Err(ImageCodecError::EncodeFailed(format!(
            "expected {expected} RGB8 bytes for {width}x{height}, got {}",
            rgb8.len()
        )));
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .write_image(rgb8, width, height, ColorType::Rgb8.into())
        .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
    Ok(out)
}

/// Decode PNG bytes from memory into `(width, height, rgba8)` for screenshot verification.
pub fn decode_png_bytes(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageCodecError> {
    let reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let img = reader
        .decode()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw()))
}

/// Probe `(width, height)` from in-memory PNG bytes without decoding pixel payloads.
pub fn probe_png_bytes_dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageCodecError> {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let reader = decoder
        .read_info()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let info = reader.info();
    Ok((info.width, info.height))
}

/// Stream-encode a large RGBA8 image to PNG bytes in bounded row strips (`O(width * strip_rows)` RAM).
pub fn encode_png_rgba8_by_strips(
    width: u32,
    height: u32,
    strip_rows: u32,
    mut fill_strip: impl FnMut(u32, u32, &mut [u8]),
) -> Result<Vec<u8>, ImageCodecError> {
    use std::io::Write;

    if width == 0 || height == 0 {
        return Err(ImageCodecError::EncodeFailed(
            "cannot encode zero-sized PNG".to_owned(),
        ));
    }
    let strip_h = strip_rows.max(1).min(height);
    let strip_bytes = (width as usize)
        .checked_mul(strip_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ImageCodecError::EncodeFailed("PNG strip dimensions overflow".to_owned()))?;
    let mut strip_buf = vec![0u8; strip_bytes];
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        let mut stream = writer
            .stream_writer()
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        let mut y = 0u32;
        while y < height {
            let rows = strip_h.min(height - y);
            let used = (width as usize) * (rows as usize) * 4;
            let slice = &mut strip_buf[..used];
            slice.fill(0);
            fill_strip(y, rows, slice);
            stream
                .write_all(slice)
                .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
            y += rows;
        }
        stream
            .finish()
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        writer
            .finish()
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
    }
    Ok(out)
}

/// PNG DEFLATE compression preset for [`EncodeImageOptions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PngCompression {
    #[default]
    Default,
    Fast,
    Best,
    Uncompressed,
}

/// PNG scanline filter preset for [`EncodeImageOptions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PngFilter {
    #[default]
    Adaptive,
    Paeth,
    Sub,
    Up,
    Avg,
    NoFilter,
}

/// TIFF compression preset for [`EncodeImageOptions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TiffCompression {
    #[default]
    Uncompressed,
    Lzw,
    Deflate,
    Packbits,
}

/// Format-specific encoding options for [`encode_image_rgba8_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeImageOptions {
    /// Quality (`10..=100`) used for lossy JPEG encoding.
    pub jpeg_quality: u8,
    /// RGB matte color used when flattening transparent pixels into non-alpha formats.
    pub alpha_matte: [u8; 3],
    /// PNG compression level.
    pub png_compression: PngCompression,
    /// PNG scanline filter.
    pub png_filter: PngFilter,
    /// TIFF compression algorithm.
    pub tiff_compression: TiffCompression,
    /// Preserve the alpha channel when the target format supports both RGB and RGBA
    /// (`png`, `webp`, `tiff`, `bmp`, `tga`, `qoi`, `pnm`, `exr`).
    pub include_alpha: bool,
    /// Write ASCII PPM (`P3`) instead of binary (`P6`/`P7`) for `pnm`/`ppm`.
    pub pnm_ascii: bool,
    /// Maximum edge size (`16..=256`) when writing `.ico` icons.
    pub ico_max_size: u16,
}

impl Default for EncodeImageOptions {
    fn default() -> Self {
        Self {
            jpeg_quality: 90,
            alpha_matte: [255, 255, 255],
            png_compression: PngCompression::Default,
            png_filter: PngFilter::Adaptive,
            tiff_compression: TiffCompression::Uncompressed,
            include_alpha: true,
            pnm_ascii: false,
            ico_max_size: 256,
        }
    }
}

fn flatten_rgba8_to_rgb8(rgba: &[u8], matte: [u8; 3]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        let inv = 255 - a;
        rgb.push(((u32::from(px[0]) * a + u32::from(matte[0]) * inv) / 255) as u8);
        rgb.push(((u32::from(px[1]) * a + u32::from(matte[1]) * inv) / 255) as u8);
        rgb.push(((u32::from(px[2]) * a + u32::from(matte[2]) * inv) / 255) as u8);
    }
    rgb
}

fn srgb_u8_to_linear_f32(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn encode_tiff_with_options(
    rgba: &[u8],
    width: u32,
    height: u32,
    options: &EncodeImageOptions,
) -> Result<Vec<u8>, ImageCodecError> {
    use tiff::encoder::colortype::{RGB8, RGBA8};
    use tiff::encoder::{Compression, DeflateLevel, TiffEncoder as RawTiffEncoder};

    let compression = match options.tiff_compression {
        TiffCompression::Uncompressed => Compression::Uncompressed,
        TiffCompression::Lzw => Compression::Lzw,
        TiffCompression::Deflate => Compression::Deflate(DeflateLevel::default()),
        TiffCompression::Packbits => Compression::Packbits,
    };
    let mut out = Cursor::new(Vec::new());
    let mut enc = RawTiffEncoder::new(&mut out)
        .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?
        .with_compression(compression);
    let write_res = if options.include_alpha {
        enc.write_image::<RGBA8>(width, height, rgba)
    } else {
        let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
        enc.write_image::<RGB8>(width, height, &rgb)
    };
    write_res.map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
    Ok(out.into_inner())
}

/// Encode straight RGBA8 pixels to common raster export formats (`png`, `jpg`/`jpeg`/`jpe`/`jfif`,
/// `webp`, `tif`/`tiff`, `bmp`, `tga`, `qoi`, `ico`, `gif`, `ppm`/`pnm`/`pam`, `hdr`, `exr`, `ff`).
pub fn encode_image_rgba8(
    rgba: &[u8],
    width: u32,
    height: u32,
    ext_or_format: &str,
    jpeg_quality: u8,
) -> Result<Vec<u8>, ImageCodecError> {
    encode_image_rgba8_with_options(
        rgba,
        width,
        height,
        ext_or_format,
        &EncodeImageOptions {
            jpeg_quality,
            ..EncodeImageOptions::default()
        },
    )
}

/// Encode straight RGBA8 pixels to common raster export formats with format-specific options.
pub fn encode_image_rgba8_with_options(
    rgba: &[u8],
    width: u32,
    height: u32,
    ext_or_format: &str,
    options: &EncodeImageOptions,
) -> Result<Vec<u8>, ImageCodecError> {
    if width == 0 || height == 0 {
        return Err(ImageCodecError::EncodeFailed(
            "cannot encode zero-sized image".to_owned(),
        ));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ImageCodecError::EncodeFailed("image dimensions overflow".to_owned()))?;
    if rgba.len() != expected {
        return Err(ImageCodecError::EncodeFailed(format!(
            "expected {expected} RGBA8 bytes for {width}x{height}, got {}",
            rgba.len()
        )));
    }

    let fmt = ext_or_format
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let mut out = Vec::new();
    match fmt.as_str() {
        "png" => {
            use image::codecs::png::{CompressionType, FilterType};
            let compression = match options.png_compression {
                PngCompression::Default => CompressionType::Default,
                PngCompression::Fast => CompressionType::Fast,
                PngCompression::Best => CompressionType::Best,
                PngCompression::Uncompressed => CompressionType::Uncompressed,
            };
            let filter = match options.png_filter {
                PngFilter::Adaptive => FilterType::Adaptive,
                PngFilter::Paeth => FilterType::Paeth,
                PngFilter::Sub => FilterType::Sub,
                PngFilter::Up => FilterType::Up,
                PngFilter::Avg => FilterType::Avg,
                PngFilter::NoFilter => FilterType::NoFilter,
            };
            let enc = PngEncoder::new_with_quality(&mut out, compression, filter);
            if options.include_alpha {
                enc.write_image(rgba, width, height, ColorType::Rgba8.into())
            } else {
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                enc.write_image(&rgb, width, height, ColorType::Rgb8.into())
            }
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "jpg" | "jpeg" | "jpe" | "jfif" => {
            let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
            return encode_jpeg_rgb8(width, height, &rgb, options.jpeg_quality.clamp(10, 100));
        }
        "webp" => {
            let enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
            if options.include_alpha {
                enc.write_image(rgba, width, height, ColorType::Rgba8.into())
            } else {
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                enc.write_image(&rgb, width, height, ColorType::Rgb8.into())
            }
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "tif" | "tiff" => return encode_tiff_with_options(rgba, width, height, options),
        "bmp" => {
            let enc = image::codecs::bmp::BmpEncoder::new(&mut out);
            if options.include_alpha {
                enc.write_image(rgba, width, height, ColorType::Rgba8.into())
            } else {
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                enc.write_image(&rgb, width, height, ColorType::Rgb8.into())
            }
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "tga" => {
            let enc = image::codecs::tga::TgaEncoder::new(&mut out);
            if options.include_alpha {
                enc.write_image(rgba, width, height, ColorType::Rgba8.into())
            } else {
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                enc.write_image(&rgb, width, height, ColorType::Rgb8.into())
            }
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "qoi" => {
            let enc = image::codecs::qoi::QoiEncoder::new(&mut out);
            if options.include_alpha {
                enc.write_image(rgba, width, height, ColorType::Rgba8.into())
            } else {
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                enc.write_image(&rgb, width, height, ColorType::Rgb8.into())
            }
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "ico" => {
            let img = RgbaImage::from_raw(width, height, rgba.to_vec())
                .ok_or_else(|| ImageCodecError::EncodeFailed("ICO RGBA mismatch".to_owned()))?;
            let max_edge = u32::from(options.ico_max_size.clamp(16, 256));
            let prepared = if width > max_edge || height > max_edge {
                image::DynamicImage::ImageRgba8(img)
                    .thumbnail(max_edge, max_edge)
                    .to_rgba8()
            } else {
                img
            };
            let (iw, ih) = prepared.dimensions();
            image::codecs::ico::IcoEncoder::new(Cursor::new(&mut out))
                .write_image(prepared.as_raw(), iw, ih, ColorType::Rgba8.into())
                .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "gif" => {
            let img = RgbaImage::from_raw(width, height, rgba.to_vec())
                .ok_or_else(|| ImageCodecError::EncodeFailed("GIF RGBA mismatch".to_owned()))?;
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Gif)
                .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "ppm" | "pnm" | "pam" => {
            use image::codecs::pnm::{PnmEncoder, PnmSubtype, SampleEncoding};
            if fmt == "pam" || (fmt == "pnm" && options.include_alpha && !options.pnm_ascii) {
                PnmEncoder::new(&mut out)
                    .with_subtype(PnmSubtype::ArbitraryMap)
                    .write_image(rgba, width, height, ColorType::Rgba8.into())
                    .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
            } else {
                let encoding = if options.pnm_ascii {
                    SampleEncoding::Ascii
                } else {
                    SampleEncoding::Binary
                };
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                PnmEncoder::new(&mut out)
                    .with_subtype(PnmSubtype::Pixmap(encoding))
                    .write_image(&rgb, width, height, ColorType::Rgb8.into())
                    .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
            }
        }
        "hdr" => {
            let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
            let pixels: Vec<image::Rgb<f32>> = rgb
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| {
                    image::Rgb([
                        srgb_u8_to_linear_f32(c[0]),
                        srgb_u8_to_linear_f32(c[1]),
                        srgb_u8_to_linear_f32(c[2]),
                    ])
                })
                .collect();
            image::codecs::hdr::HdrEncoder::new(&mut out)
                .encode(&pixels, width as usize, height as usize)
                .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "exr" => {
            let mut cursor = Cursor::new(&mut out);
            let enc = image::codecs::openexr::OpenExrEncoder::new(&mut cursor);
            if options.include_alpha {
                let mut f32_bytes = Vec::with_capacity(rgba.len() * 4);
                for px in rgba.as_chunks::<4>().0 {
                    for &c in &px[..3] {
                        f32_bytes.extend_from_slice(&srgb_u8_to_linear_f32(c).to_ne_bytes());
                    }
                    let a = f32::from(px[3]) / 255.0;
                    f32_bytes.extend_from_slice(&a.to_ne_bytes());
                }
                enc.write_image(&f32_bytes, width, height, image::ExtendedColorType::Rgba32F)
            } else {
                let rgb = flatten_rgba8_to_rgb8(rgba, options.alpha_matte);
                let mut f32_bytes = Vec::with_capacity(rgb.len() * 4);
                for &c in &rgb {
                    f32_bytes.extend_from_slice(&srgb_u8_to_linear_f32(c).to_ne_bytes());
                }
                enc.write_image(&f32_bytes, width, height, image::ExtendedColorType::Rgb32F)
            }
            .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        "ff" => {
            let mut rgba16 = Vec::with_capacity(rgba.len() * 2);
            for &c in rgba {
                rgba16.extend_from_slice(&(u16::from(c) * 257).to_ne_bytes());
            }
            image::codecs::farbfeld::FarbfeldEncoder::new(&mut out)
                .write_image(&rgba16, width, height, ColorType::Rgba16.into())
                .map_err(|e| ImageCodecError::EncodeFailed(e.to_string()))?;
        }
        _ => return Err(ImageCodecError::UnsupportedFormat(fmt)),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;

    #[test]
    fn multi_format_decode_webp_bmp_gif_qoi_svg_and_limit_enforcement() {
        let dir = std::env::temp_dir().join(format!("comp-image-p4-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. PNG & JPEG
        let png_path = dir.join("red.png");
        let rgba = [255u8, 0, 0, 255].repeat(16 * 12);
        fs::write(&png_path, encode_png_rgba8(16, 12, &rgba).unwrap()).unwrap();
        let d_png = decode_rgba8(&png_path, &DecodeLimits::default()).unwrap();
        assert_eq!(
            (d_png.width, d_png.height, d_png.format),
            (16, 12, ImageFormatKind::Png)
        );

        let jpg_path = dir.join("blue.jpg");
        let rgb = [0u8, 64, 255].repeat(16 * 16);
        fs::write(&jpg_path, encode_jpeg_rgb8(16, 16, &rgb, 95).unwrap()).unwrap();
        let d_jpg = decode_rgba8(&jpg_path, &DecodeLimits::default()).unwrap();
        assert_eq!(d_jpg.format, ImageFormatKind::Jpeg);

        // 2. WebP, BMP, QOI, TIFF roundtrip via `image` encoders
        let src_img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            12,
            10,
            image::Rgba([40, 210, 90, 255]),
        ));
        for (ext, expected_fmt) in [
            ("webp", ImageFormatKind::Webp),
            ("bmp", ImageFormatKind::Bmp),
            ("qoi", ImageFormatKind::Qoi),
            ("tiff", ImageFormatKind::Tiff),
        ] {
            let p = dir.join(format!("sample.{ext}"));
            src_img.save(&p).unwrap();
            let d = decode_rgba8(&p, &DecodeLimits::default()).unwrap();
            assert_eq!((d.width, d.height, d.format), (12, 10, expected_fmt));
        }

        // 3. Vector SVG
        #[cfg(feature = "extended-formats")]
        {
            let svg_path = dir.join("icon.svg");
            fs::write(
                &svg_path,
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="32"><rect width="48" height="32" fill="#22c55e"/></svg>"##,
            )
            .unwrap();
            let d_svg = decode_rgba8(&svg_path, &DecodeLimits::default()).unwrap();
            assert_eq!(
                (d_svg.width, d_svg.height, d_svg.format),
                (48, 32, ImageFormatKind::Svg)
            );
        }

        // 4. Dimension & corrupt & missing checks
        let tight = DecodeLimits {
            max_file_bytes: 1024 * 1024,
            max_dimension: 8,
            max_pixels: 64,
        };
        assert_eq!(
            decode_rgba8(&png_path, &tight).unwrap_err().code(),
            "dimensions_exceeded"
        );

        let bad_path = dir.join("corrupt.png");
        fs::write(&bad_path, b"\x89PNG\r\n\x1a\nnot-a-valid-png").unwrap();
        assert_eq!(
            decode_rgba8(&bad_path, &DecodeLimits::default())
                .unwrap_err()
                .code(),
            "corrupt_image"
        );
        assert_eq!(
            decode_rgba8(&dir.join("missing.png"), &DecodeLimits::default())
                .unwrap_err()
                .code(),
            "file_not_found"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encode_image_rgba8_formats_and_strip_png_roundtrip() {
        // 1. Multi-format encoding + decode verification
        let w = 16u32;
        let h = 12u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 16) as u8, (y * 20) as u8, 120, 255]);
            }
        }
        for (ext, expected_fmt) in [
            ("png", ImageFormat::Png),
            ("jpg", ImageFormat::Jpeg),
            ("jpeg", ImageFormat::Jpeg),
            ("webp", ImageFormat::WebP),
            ("tif", ImageFormat::Tiff),
            ("tiff", ImageFormat::Tiff),
            ("bmp", ImageFormat::Bmp),
            ("tga", ImageFormat::Tga),
            ("qoi", ImageFormat::Qoi),
            ("ico", ImageFormat::Ico),
            ("gif", ImageFormat::Gif),
            ("ppm", ImageFormat::Pnm),
            ("hdr", ImageFormat::Hdr),
            ("exr", ImageFormat::OpenExr),
            ("ff", ImageFormat::Farbfeld),
        ] {
            let encoded = encode_image_rgba8(&rgba, w, h, ext, 90)
                .unwrap_or_else(|e| panic!("encode {ext} failed: {e}"));
            let decoded = ImageReader::with_format(Cursor::new(&encoded), expected_fmt)
                .decode()
                .unwrap_or_else(|e| panic!("decode {ext} failed: {e}"))
                .to_rgba8();
            assert_eq!(
                decoded.dimensions(),
                (w, h),
                "dimensions mismatch for {ext}"
            );
        }

        // 2. JPEG composites transparent pixels over white [255, 255, 255]
        let transparent_px = [0u8, 0, 0, 0].repeat(4 * 4);
        let jpg_bytes = encode_image_rgba8(&transparent_px, 4, 4, ".JPG", 95).unwrap();
        let jpg_dec = ImageReader::with_format(Cursor::new(&jpg_bytes), ImageFormat::Jpeg)
            .decode()
            .unwrap()
            .to_rgba8();
        for px in jpg_dec.pixels() {
            assert!(
                px[0] >= 250 && px[1] >= 250 && px[2] >= 250,
                "expected white JPEG composite, got {px:?}"
            );
        }

        // 3. ICO downscales > 256 px to <= 256 via thumbnail
        let large_rgba = [40u8, 120, 220, 255].repeat(300 * 200);
        let ico_bytes = encode_image_rgba8(&large_rgba, 300, 200, "ico", 90).unwrap();
        let ico_dec = ImageReader::with_format(Cursor::new(&ico_bytes), ImageFormat::Ico)
            .decode()
            .unwrap();
        assert!(ico_dec.width() <= 256 && ico_dec.height() <= 256);
        assert_eq!(ico_dec.width(), 256);

        // 4. Error paths
        assert_eq!(
            encode_image_rgba8(&rgba, 0, 12, "png", 90)
                .unwrap_err()
                .code(),
            "encode_failed"
        );
        assert_eq!(
            encode_image_rgba8(&[0u8; 4], w, h, "png", 90)
                .unwrap_err()
                .code(),
            "encode_failed"
        );
        assert_eq!(
            encode_image_rgba8(&rgba, w, h, "avif", 90)
                .unwrap_err()
                .code(),
            "unsupported_format"
        );

        // 5. Format-specific options: PNG compression, TIFF compression, JPEG matte, ICO size, PNM ASCII
        let png_fast = encode_image_rgba8_with_options(
            &rgba,
            w,
            h,
            "png",
            &EncodeImageOptions {
                png_compression: PngCompression::Fast,
                png_filter: PngFilter::NoFilter,
                ..EncodeImageOptions::default()
            },
        )
        .unwrap();
        let png_best = encode_image_rgba8_with_options(
            &rgba,
            w,
            h,
            "png",
            &EncodeImageOptions {
                png_compression: PngCompression::Best,
                png_filter: PngFilter::Paeth,
                include_alpha: false,
                ..EncodeImageOptions::default()
            },
        )
        .unwrap();
        assert!(png_best.len() <= png_fast.len());

        for comp in [
            TiffCompression::Uncompressed,
            TiffCompression::Lzw,
            TiffCompression::Deflate,
            TiffCompression::Packbits,
        ] {
            let tiff_bytes = encode_image_rgba8_with_options(
                &rgba,
                w,
                h,
                "tiff",
                &EncodeImageOptions {
                    tiff_compression: comp,
                    ..EncodeImageOptions::default()
                },
            )
            .unwrap();
            let tiff_dec = ImageReader::with_format(Cursor::new(&tiff_bytes), ImageFormat::Tiff)
                .decode()
                .unwrap();
            assert_eq!(tiff_dec.width(), w);
            assert_eq!(tiff_dec.height(), h);
        }

        let ico_small = encode_image_rgba8_with_options(
            &large_rgba,
            300,
            200,
            "ico",
            &EncodeImageOptions {
                ico_max_size: 48,
                ..EncodeImageOptions::default()
            },
        )
        .unwrap();
        let ico_small_dec = ImageReader::with_format(Cursor::new(&ico_small), ImageFormat::Ico)
            .decode()
            .unwrap();
        assert_eq!(ico_small_dec.width(), 48);

        let ppm_ascii = encode_image_rgba8_with_options(
            &rgba,
            w,
            h,
            "ppm",
            &EncodeImageOptions {
                pnm_ascii: true,
                ..EncodeImageOptions::default()
            },
        )
        .unwrap();
        assert!(ppm_ascii.starts_with(b"P3"));

        // 6. Strip PNG encoder + dimension prober
        let strip_png = encode_png_rgba8_by_strips(32, 20, 7, |y0, rows, buf| {
            for r in 0..rows {
                let y = y0 + r;
                for x in 0..32u32 {
                    let off = ((r * 32 + x) * 4) as usize;
                    buf[off..off + 4].copy_from_slice(&[(x * 7) as u8, (y * 11) as u8, 200, 255]);
                }
            }
        })
        .unwrap();
        assert_eq!(probe_png_bytes_dimensions(&strip_png).unwrap(), (32, 20));
        let (pw, ph, dec_px) = decode_png_bytes(&strip_png).unwrap();
        assert_eq!((pw, ph), (32, 20));
        assert_eq!(
            &dec_px[((13 * 32 + 5) * 4)..((13 * 32 + 5) * 4 + 4)],
            &[35, 143, 200, 255]
        );
    }

    #[cfg(feature = "extended-formats")]
    #[test]
    fn decode_psd_stack_bytes_handles_flattened_multilayer_and_inverted_bounds() {
        fn push_be16(out: &mut Vec<u8>, v: u16) {
            out.extend_from_slice(&v.to_be_bytes());
        }
        fn push_be32(out: &mut Vec<u8>, v: u32) {
            out.extend_from_slice(&v.to_be_bytes());
        }
        fn push_ibe32(out: &mut Vec<u8>, v: i32) {
            out.extend_from_slice(&v.to_be_bytes());
        }

        // Helper to build a synthetic uncompressed 8BPS RGBA PSD
        struct SpecLayer<'a> {
            top: i32,
            left: i32,
            bottom: i32,
            right: i32,
            blend: &'a [u8; 4],
            opacity: u8,
            clipping: u8,
            flags: u8,
            name: &'a str,
            rgba: [u8; 4],
        }

        fn build_psd(w: u32, h: u32, layers: &[SpecLayer<'_>], composite_px: [u8; 4]) -> Vec<u8> {
            let mut out = Vec::new();
            // Header (26 bytes)
            out.extend_from_slice(b"8BPS");
            push_be16(&mut out, 1);
            out.extend_from_slice(&[0u8; 6]);
            push_be16(&mut out, 4); // RGBA
            push_be32(&mut out, h);
            push_be32(&mut out, w);
            push_be16(&mut out, 8);
            push_be16(&mut out, 3); // RGB

            // Color mode data + Image resources (empty)
            push_be32(&mut out, 0);
            push_be32(&mut out, 0);

            // Layer & Mask Information section
            if layers.is_empty() {
                push_be32(&mut out, 0);
            } else {
                let mut layer_info = Vec::new();
                layer_info.extend_from_slice(&(layers.len() as i16).to_be_bytes());

                let mut channel_blobs = Vec::new();
                for l in layers {
                    push_ibe32(&mut layer_info, l.top);
                    push_ibe32(&mut layer_info, l.left);
                    push_ibe32(&mut layer_info, l.bottom);
                    push_ibe32(&mut layer_info, l.right);

                    let lw = (l.right - l.left).max(0) as usize;
                    let lh = (l.bottom - l.top).max(0) as usize;
                    let plane_len = lw * lh;
                    let ch_len = (2 + plane_len) as u32;

                    push_be16(&mut layer_info, 4);
                    for (cid, val) in [
                        (-1i16, l.rgba[3]),
                        (0, l.rgba[0]),
                        (1, l.rgba[1]),
                        (2, l.rgba[2]),
                    ] {
                        layer_info.extend_from_slice(&cid.to_be_bytes());
                        push_be32(&mut layer_info, ch_len);
                        push_be16(&mut channel_blobs, 0); // raw compression
                        channel_blobs.resize(channel_blobs.len() + plane_len, val);
                    }

                    layer_info.extend_from_slice(b"8BIM");
                    layer_info.extend_from_slice(l.blend);
                    layer_info.push(l.opacity);
                    layer_info.push(l.clipping);
                    layer_info.push(l.flags);
                    layer_info.push(0);

                    // Extra data: mask(4)=0, blending(4)=0, pascal name (padded to 4)
                    let name_bytes = l.name.as_bytes();
                    let pad = (4 - ((name_bytes.len() + 1) % 4)) % 4;
                    let extra_len = 4 + 4 + 1 + name_bytes.len() + pad;
                    push_be32(&mut layer_info, extra_len as u32);
                    push_be32(&mut layer_info, 0);
                    push_be32(&mut layer_info, 0);
                    layer_info.push(name_bytes.len() as u8);
                    layer_info.extend_from_slice(name_bytes);
                    layer_info.resize(layer_info.len() + pad, 0);
                }
                layer_info.extend_from_slice(&channel_blobs);

                let mut section = Vec::new();
                push_be32(&mut section, layer_info.len() as u32);
                section.extend_from_slice(&layer_info);
                push_be32(&mut section, 0); // global layer mask info

                push_be32(&mut out, section.len() as u32);
                out.extend_from_slice(&section);
            }

            // Image Data Section (merged composite, planar R, G, B, A)
            push_be16(&mut out, 0);
            let px_count = (w * h) as usize;
            for c in [
                composite_px[0],
                composite_px[1],
                composite_px[2],
                composite_px[3],
            ] {
                out.resize(out.len() + px_count, c);
            }
            out
        }

        // Case 1: Flattened PSD (0 layers -> fallback to doc.rgba())
        let flat = build_psd(4, 3, &[], [10, 20, 30, 255]);
        let flat_stack = decode_psd_stack_bytes(&flat, &DecodeLimits::default()).unwrap();
        assert_eq!((flat_stack.width, flat_stack.height), (4, 3));
        assert_eq!(flat_stack.layers.len(), 1);
        assert_eq!(flat_stack.layers[0].name, "Layer 1");
        assert_eq!(&flat_stack.layers[0].rgba[0..4], &[10, 20, 30, 255]);

        // Case 2: Multi-layer + blank name fallback + inverted rect skipped cleanly
        // Note: PSD binary stores layer records top-to-bottom (`psd` reverses them to bottom-to-top).
        let multi = build_psd(
            4,
            4,
            &[
                SpecLayer {
                    top: 0,
                    left: 0,
                    bottom: 4,
                    right: 4,
                    blend: b"mul ",
                    opacity: 128,
                    clipping: 1,
                    flags: 0x00, // hidden
                    name: "Shade",
                    rgba: [40, 80, 160, 255],
                },
                SpecLayer {
                    top: 3,
                    left: 0,
                    bottom: 1, // inverted: bottom < top -> skipped without panic
                    right: 4,
                    blend: b"norm",
                    opacity: 255,
                    clipping: 0,
                    flags: 0x02,
                    name: "Inverted",
                    rgba: [0, 0, 0, 0],
                },
                SpecLayer {
                    top: 0,
                    left: 0,
                    bottom: 4,
                    right: 4,
                    blend: b"norm",
                    opacity: 255,
                    clipping: 0,
                    flags: 0x02, // visible in psd 0.3.5
                    name: "",
                    rgba: [200, 10, 20, 255],
                },
            ],
            [0, 0, 0, 255],
        );
        let stack = decode_psd_stack_bytes(&multi, &DecodeLimits::default()).unwrap();
        assert_eq!(stack.layers.len(), 2);
        assert_eq!(stack.layers[0].name, "Layer 1");
        assert!(stack.layers[0].visible);
        assert!(!stack.layers[0].clipped_to_below);
        assert_eq!(stack.layers[0].blend_mode, "normal");
        assert_eq!(&stack.layers[0].rgba[0..4], &[200, 10, 20, 255]);

        assert_eq!(stack.layers[1].name, "Shade");
        assert!(!stack.layers[1].visible);
        assert!(stack.layers[1].clipped_to_below);
        assert_eq!(stack.layers[1].blend_mode, "multiply");
        assert!((stack.layers[1].opacity - (128.0 / 255.0)).abs() < 1e-4);
        assert_eq!(&stack.layers[1].rgba[0..4], &[40, 80, 160, 255]);
    }
}
