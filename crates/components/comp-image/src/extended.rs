//! Extended pure-Rust format handlers (`JPEG XL`, `SVG / SVGZ`, `PSD`, `CUR`, `ICNS`,
//! and fast embedded-JPEG Camera RAW preview extraction).

use std::fs;
use std::io::Cursor;
#[cfg(feature = "extended-formats")]
use std::io::Read;
use std::path::Path;

use image::{ImageFormat, ImageReader, RgbaImage};

use crate::lazy_ffi::decode_via_external_cli;
use crate::{DecodeLimits, ImageCodecError, check_dimensions};

#[derive(Debug, Clone)]
pub struct PsdLayerData {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub opacity: f32,
    pub visible: bool,
    pub blend_mode: String,
    pub clipped_to_below: bool,
}

#[derive(Debug, Clone)]
pub struct PsdStackData {
    pub width: u32,
    pub height: u32,
    pub layers: Vec<PsdLayerData>,
}

#[cfg(feature = "extended-formats")]
pub fn probe_svg_bytes(
    raw: &[u8],
    compressed: bool,
    limits: &DecodeLimits,
) -> Result<(u32, u32), ImageCodecError> {
    let bytes = decompress_svg_bytes(raw, compressed)?;
    let tree = usvg::Tree::from_data(&bytes, &usvg::Options::default())
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let sz = tree.size();
    let w = sz.width().ceil().max(1.0) as u32;
    let h = sz.height().ceil().max(1.0) as u32;
    check_dimensions(w, h, limits)?;
    Ok((w, h))
}

#[cfg(feature = "extended-formats")]
pub fn probe_svg(
    path: &Path,
    compressed: bool,
    limits: &DecodeLimits,
) -> Result<(u32, u32), ImageCodecError> {
    let raw = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    probe_svg_bytes(&raw, compressed, limits)
}

#[cfg(feature = "extended-formats")]
pub fn decode_svg_bytes(
    raw: &[u8],
    compressed: bool,
    limits: &DecodeLimits,
    max_edge_override: Option<u32>,
) -> Result<(u32, u32, RgbaImage), ImageCodecError> {
    let bytes = decompress_svg_bytes(raw, compressed)?;
    let tree = usvg::Tree::from_data(&bytes, &usvg::Options::default())
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let sz = tree.size();
    let orig_w = sz.width().ceil().max(1.0) as u32;
    let orig_h = sz.height().ceil().max(1.0) as u32;
    check_dimensions(orig_w, orig_h, limits)?;

    let (target_w, target_h) = if let Some(max_edge) = max_edge_override
        && (orig_w > max_edge || orig_h > max_edge)
    {
        let scale = (max_edge as f32 / orig_w as f32).min(max_edge as f32 / orig_h as f32);
        (
            ((orig_w as f32) * scale).round().max(1.0) as u32,
            ((orig_h as f32) * scale).round().max(1.0) as u32,
        )
    } else {
        (orig_w, orig_h)
    };

    let mut pixmap = resvg::tiny_skia::Pixmap::new(target_w, target_h)
        .ok_or_else(|| ImageCodecError::CorruptImage("failed to allocate SVG pixmap".to_owned()))?;
    let sx = (target_w as f32) / sz.width().max(1e-3);
    let sy = (target_h as f32) / sz.height().max(1e-3);
    let transform = resvg::tiny_skia::Transform::from_scale(sx, sy);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut raw_px = pixmap.take();
    for px in raw_px.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = f32::from(a) / 255.0;
            px[0] = (f32::from(px[0]) / af).round().clamp(0.0, 255.0) as u8;
            px[1] = (f32::from(px[1]) / af).round().clamp(0.0, 255.0) as u8;
            px[2] = (f32::from(px[2]) / af).round().clamp(0.0, 255.0) as u8;
        }
    }
    let rgba = RgbaImage::from_raw(target_w, target_h, raw_px)
        .ok_or_else(|| ImageCodecError::CorruptImage("SVG buffer size mismatch".to_owned()))?;
    Ok((orig_w, orig_h, rgba))
}

#[cfg(feature = "extended-formats")]
pub fn decode_svg(
    path: &Path,
    compressed: bool,
    limits: &DecodeLimits,
    max_edge_override: Option<u32>,
) -> Result<(u32, u32, RgbaImage), ImageCodecError> {
    let raw = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    decode_svg_bytes(&raw, compressed, limits, max_edge_override)
}

#[cfg(feature = "extended-formats")]
fn decompress_svg_bytes(raw: &[u8], compressed: bool) -> Result<Vec<u8>, ImageCodecError> {
    if !compressed && !raw.starts_with(&[0x1F, 0x8B]) {
        return Ok(raw.to_vec());
    }
    let mut dec = flate2::read::GzDecoder::new(Cursor::new(raw));
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| ImageCodecError::CorruptImage(format!("invalid svgz stream: {e}")))?;
    Ok(out)
}

#[cfg(feature = "extended-formats")]
pub fn probe_jxl_bytes(bytes: &[u8], limits: &DecodeLimits) -> Result<(u32, u32), ImageCodecError> {
    let img = jxl_oxide::JxlImage::builder()
        .read(Cursor::new(bytes))
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let (w, h) = (img.width(), img.height());
    check_dimensions(w, h, limits)?;
    Ok((w, h))
}

#[cfg(feature = "extended-formats")]
pub fn probe_jxl(path: &Path, limits: &DecodeLimits) -> Result<(u32, u32), ImageCodecError> {
    let img = jxl_oxide::JxlImage::builder()
        .open(path)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let (w, h) = (img.width(), img.height());
    check_dimensions(w, h, limits)?;
    Ok((w, h))
}

#[cfg(feature = "extended-formats")]
fn render_jxl_image(
    img: jxl_oxide::JxlImage,
    limits: &DecodeLimits,
) -> Result<RgbaImage, ImageCodecError> {
    let (w, h) = (img.width(), img.height());
    check_dimensions(w, h, limits)?;
    let render = img
        .render_frame(0)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let mut stream = render.stream();
    let ch = stream.channels() as usize;
    let total_pixels = (w as usize).saturating_mul(h as usize);
    let mut samples = vec![0u8; total_pixels.saturating_mul(ch)];
    stream.write_to_buffer(&mut samples);

    let mut rgba = vec![0u8; total_pixels * 4];
    match ch {
        1 => {
            for (i, &l) in samples.iter().enumerate() {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[l, l, l, 255]);
            }
        }
        2 => {
            for (i, px) in samples.as_chunks::<2>().0.iter().enumerate() {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        3 => {
            for (i, px) in samples.as_chunks::<3>().0.iter().enumerate() {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        _ => {
            for (i, px) in samples.chunks_exact(ch.max(4)).enumerate() {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[px[0], px[1], px[2], px[3]]);
            }
        }
    }
    RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| ImageCodecError::CorruptImage("JXL RGBA mismatch".to_owned()))
}

#[cfg(feature = "extended-formats")]
pub fn decode_jxl_bytes(bytes: &[u8], limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let img = jxl_oxide::JxlImage::builder()
        .read(Cursor::new(bytes))
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    render_jxl_image(img, limits)
}

#[cfg(feature = "extended-formats")]
pub fn decode_jxl(path: &Path, limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let img = jxl_oxide::JxlImage::builder()
        .open(path)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    render_jxl_image(img, limits)
}

#[cfg(feature = "extended-formats")]
pub fn probe_psd_bytes(hdr: &[u8], limits: &DecodeLimits) -> Result<(u32, u32), ImageCodecError> {
    if hdr.len() < 22 || &hdr[0..4] != b"8BPS" {
        return Err(ImageCodecError::CorruptImage(
            "invalid PSD magic".to_owned(),
        ));
    }
    let h = u32::from_be_bytes([hdr[14], hdr[15], hdr[16], hdr[17]]);
    let w = u32::from_be_bytes([hdr[18], hdr[19], hdr[20], hdr[21]]);
    check_dimensions(w, h, limits)?;
    Ok((w, h))
}

#[cfg(feature = "extended-formats")]
pub fn probe_psd(path: &Path, limits: &DecodeLimits) -> Result<(u32, u32), ImageCodecError> {
    let mut f = fs::File::open(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    let mut hdr = [0u8; 26];
    f.read_exact(&mut hdr)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    probe_psd_bytes(&hdr, limits)
}

#[cfg(feature = "extended-formats")]
pub fn decode_psd_bytes(bytes: &[u8], limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let _ = probe_psd_bytes(bytes, limits)?;
    let doc =
        psd::Psd::from_bytes(bytes).map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let (w, h) = (doc.width(), doc.height());
    check_dimensions(w, h, limits)?;
    RgbaImage::from_raw(w, h, doc.rgba())
        .ok_or_else(|| ImageCodecError::CorruptImage("PSD RGBA mismatch".to_owned()))
}

#[cfg(feature = "extended-formats")]
pub fn decode_psd(path: &Path, limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let _ = probe_psd(path, limits)?;
    let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    decode_psd_bytes(&bytes, limits)
}

#[cfg(feature = "extended-formats")]
fn map_psd_blend_mode(debug_name: &str) -> &'static str {
    match debug_name {
        "Multiply" => "multiply",
        "Screen" => "screen",
        "Overlay" => "overlay",
        "Darken" => "darken",
        "Lighten" => "lighten",
        "Difference" => "difference",
        _ => "normal",
    }
}

#[cfg(feature = "extended-formats")]
pub fn decode_psd_stack_bytes(
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Result<PsdStackData, ImageCodecError> {
    let _ = probe_psd_bytes(bytes, limits)?;
    let doc =
        psd::Psd::from_bytes(bytes).map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let (w, h) = (doc.width(), doc.height());
    check_dimensions(w, h, limits)?;
    let expected_len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or(ImageCodecError::DimensionsExceeded {
            width: w,
            height: h,
            max_dimension: limits.max_dimension,
            max_pixels: limits.max_pixels,
        })?;

    let mut layers = Vec::new();
    for psd_layer in doc.layers() {
        if psd_layer.layer_bottom() < psd_layer.layer_top()
            || psd_layer.layer_right() < psd_layer.layer_left()
        {
            continue;
        }
        let Ok(rgba) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| psd_layer.rgba()))
        else {
            continue;
        };
        if rgba.len() != expected_len {
            continue;
        }
        let name = if psd_layer.name().trim().is_empty() {
            format!("Layer {}", layers.len() + 1)
        } else {
            psd_layer.name().to_owned()
        };
        layers.push(PsdLayerData {
            name,
            width: w,
            height: h,
            rgba,
            opacity: (f32::from(psd_layer.opacity()) / 255.0).clamp(0.0, 1.0),
            visible: psd_layer.visible(),
            blend_mode: map_psd_blend_mode(&format!("{:?}", psd_layer.blend_mode())).to_owned(),
            // `psd 0.3.5` stores `clipping == 0` (PSD base/unclipped) in `is_clipping_mask()`.
            clipped_to_below: !psd_layer.is_clipping_mask(),
        });
    }

    if layers.is_empty() {
        let rgba = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| doc.rgba())).map_err(
            |_| ImageCodecError::CorruptImage("PSD composite decode panicked".to_owned()),
        )?;
        if rgba.len() != expected_len {
            return Err(ImageCodecError::CorruptImage(
                "PSD RGBA size mismatch".to_owned(),
            ));
        }
        layers.push(PsdLayerData {
            name: "Layer 1".to_owned(),
            width: w,
            height: h,
            rgba,
            opacity: 1.0,
            visible: true,
            blend_mode: "normal".to_owned(),
            clipped_to_below: false,
        });
    }

    Ok(PsdStackData {
        width: w,
        height: h,
        layers,
    })
}

#[cfg(feature = "extended-formats")]
pub fn decode_psd_stack(
    path: &Path,
    limits: &DecodeLimits,
) -> Result<PsdStackData, ImageCodecError> {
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
    if meta.len() > limits.max_file_bytes {
        return Err(ImageCodecError::FileTooLarge {
            actual: meta.len(),
            limit: limits.max_file_bytes,
        });
    }
    let _ = probe_psd(path, limits)?;
    let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    decode_psd_stack_bytes(&bytes, limits)
}

#[cfg(not(feature = "extended-formats"))]
pub fn decode_psd_stack_bytes(
    _bytes: &[u8],
    _limits: &DecodeLimits,
) -> Result<PsdStackData, ImageCodecError> {
    Err(ImageCodecError::UnsupportedFormat("psd".to_owned()))
}

#[cfg(not(feature = "extended-formats"))]
pub fn decode_psd_stack(
    _path: &Path,
    _limits: &DecodeLimits,
) -> Result<PsdStackData, ImageCodecError> {
    Err(ImageCodecError::UnsupportedFormat("psd".to_owned()))
}

pub fn decode_cur_bytes(raw: &[u8], limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let mut bytes = raw.to_vec();
    if bytes.len() >= 4 && bytes[0..4] == [0, 0, 2, 0] {
        bytes[2] = 1; // Patch CUR header type -> ICO so `image::ico` decodes it directly
    }
    let reader = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Ico);
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    check_dimensions(w, h, limits)?;
    let img = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Ico)
        .decode()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    Ok(img.to_rgba8())
}

pub fn decode_cur(path: &Path, limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let raw = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    decode_cur_bytes(&raw, limits)
}

pub fn decode_icns_bytes(
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Result<RgbaImage, ImageCodecError> {
    if bytes.len() < 8 || &bytes[0..4] != b"icns" {
        return Err(ImageCodecError::CorruptImage(
            "invalid ICNS header".to_owned(),
        ));
    }
    let total_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let end = total_len.min(bytes.len());
    const PRIO: [&[u8; 4]; 11] = [
        b"ic10", b"ic09", b"ic14", b"ic08", b"ic13", b"ic07", b"ic12", b"icp6", b"ic11", b"icp5",
        b"icp4",
    ];
    let mut best: Option<(usize, &[u8])> = None;
    let mut off = 8usize;
    while off + 8 <= end {
        let Ok(tag) = <[u8; 4]>::try_from(&bytes[off..off + 4]) else {
            break;
        };
        let clen = u32::from_be_bytes([
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ]) as usize;
        if clen < 8 || off + clen > end {
            break;
        }
        let payload = &bytes[off + 8..off + clen];
        if payload.starts_with(b"\x89PNG\r\n\x1a\n")
            && let Some(p) = PRIO.iter().position(|&t| t == &tag)
            && best.is_none_or(|(bp, _)| p < bp)
        {
            best = Some((p, payload));
        }
        off += clen;
    }

    if let Some((_, png_payload)) = best {
        let r1 = ImageReader::with_format(Cursor::new(png_payload), ImageFormat::Png);
        let (w, h) = r1
            .into_dimensions()
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
        check_dimensions(w, h, limits)?;
        let decoded = ImageReader::with_format(Cursor::new(png_payload), ImageFormat::Png)
            .decode()
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
        return Ok(decoded.to_rgba8());
    }
    Err(ImageCodecError::UnsupportedFormat("icns".to_owned()))
}

pub fn decode_icns(path: &Path, limits: &DecodeLimits) -> Result<RgbaImage, ImageCodecError> {
    let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    decode_icns_bytes(&bytes, limits)
        .or_else(|_| decode_via_external_cli(path, limits, &["ffmpeg", "magick"]))
}

pub fn decode_camera_raw_bytes(
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Result<RgbaImage, ImageCodecError> {
    if let Some(jpeg_slice) = find_largest_embedded_jpeg(bytes)
        && let Ok(r1) =
            ImageReader::with_format(Cursor::new(jpeg_slice), ImageFormat::Jpeg).into_dimensions()
    {
        check_dimensions(r1.0, r1.1, limits)?;
        if let Ok(img) =
            ImageReader::with_format(Cursor::new(jpeg_slice), ImageFormat::Jpeg).decode()
        {
            return Ok(img.to_rgba8());
        }
    }
    Err(ImageCodecError::UnsupportedFormat("raw".to_owned()))
}

/// Fast Camera RAW preview loader: extracts the largest embedded full-size JPEG preview
/// directly from DSLR/mirrorless RAW containers in `< 5 ms`, falling back to external tools.
pub fn decode_camera_raw_fast(
    path: &Path,
    limits: &DecodeLimits,
) -> Result<RgbaImage, ImageCodecError> {
    let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    decode_camera_raw_bytes(&bytes, limits)
        .or_else(|_| decode_via_external_cli(path, limits, &["dcraw", "ffmpeg", "magick"]))
}

fn find_largest_embedded_jpeg(bytes: &[u8]) -> Option<&[u8]> {
    let mut best: Option<&[u8]> = None;
    let mut i = 0usize;
    while i + 4 < bytes.len() {
        // JPEG SOI + APP0/APP1 (`FF D8 FF E0` or `FF D8 FF E1` or `FF D8 FF DB`)
        if bytes[i] == 0xFF
            && bytes[i + 1] == 0xD8
            && bytes[i + 2] == 0xFF
            && matches!(bytes[i + 3], 0xE0 | 0xE1 | 0xDB)
        {
            let start = i;
            let mut j = i + 4;
            let mut eoi_end = None;
            while j + 1 < bytes.len() {
                if bytes[j] == 0xFF && bytes[j + 1] == 0xD9 {
                    eoi_end = Some(j + 2);
                    // Continue scanning only if small thumbnail; break once >= 32 KiB valid JPEG found
                    if j + 2 - start >= 32 * 1024 {
                        break;
                    }
                }
                j += 1;
            }
            if let Some(end) = eoi_end {
                let candidate = &bytes[start..end];
                if candidate.len() >= 2048 && best.is_none_or(|b| candidate.len() > b.len()) {
                    best = Some(candidate);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    best
}
