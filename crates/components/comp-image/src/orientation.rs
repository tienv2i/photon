//! Lightweight header-only EXIF orientation (`1..=8`) parser and pixel transform
//! for JPEG (`APP1 Exif`) and PNG (`eXIf` chunk).
//!
//! Reads at most the first 64 KiB of file metadata so large images never incur
//! full-file scans just to inspect orientation.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use image::{DynamicImage, RgbaImage, imageops};

const MAX_HEADER_PROBE_BYTES: usize = 64 * 1024;

/// Read EXIF orientation (`1..=8`) from a JPEG or PNG file header, returning `1`
/// when absent, unknown, or unreadable.
pub fn probe_file_orientation(path: &Path) -> u8 {
    let Ok(file) = File::open(path) else {
        return 1;
    };
    let mut buf = Vec::with_capacity(8192);
    if file
        .take(MAX_HEADER_PROBE_BYTES as u64)
        .read_to_end(&mut buf)
        .is_err()
    {
        return 1;
    }
    parse_exif_orientation_bytes(&buf)
}

/// Parse EXIF orientation (`1..=8`) from raw JPEG or PNG header bytes.
pub fn parse_exif_orientation_bytes(bytes: &[u8]) -> u8 {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return parse_jpeg_exif_orientation(bytes).unwrap_or(1);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return parse_png_exif_orientation(bytes).unwrap_or(1);
    }
    1
}

/// Apply EXIF orientation (`1..=8`) to a `DynamicImage` and return `RgbaImage`.
pub fn apply_exif_orientation(img: DynamicImage, orientation: u8) -> RgbaImage {
    let rgba = img.to_rgba8();
    apply_exif_orientation_rgba(rgba, orientation)
}

/// Apply EXIF orientation (`1..=8`) directly to an `RgbaImage`.
pub fn apply_exif_orientation_rgba(rgba: RgbaImage, orientation: u8) -> RgbaImage {
    match orientation {
        2 => imageops::flip_horizontal(&rgba),
        3 => imageops::rotate180(&rgba),
        4 => imageops::flip_vertical(&rgba),
        5 => {
            let rot = imageops::rotate90(&rgba);
            imageops::flip_horizontal(&rot)
        }
        6 => imageops::rotate90(&rgba),
        7 => {
            let rot = imageops::rotate270(&rgba);
            imageops::flip_horizontal(&rot)
        }
        8 => imageops::rotate270(&rgba),
        _ => rgba,
    }
}

/// Return `(oriented_width, oriented_height)` for raw header `(width, height)` under `orientation`.
pub const fn oriented_dimensions(width: u32, height: u32, orientation: u8) -> (u32, u32) {
    match orientation {
        5..=8 => (height, width),
        _ => (width, height),
    }
}

/// Rotate and optionally flip raw RGBA8 pixels (`flip_h`/`flip_v` applied before CW `rotation_quarters * 90°`).
pub fn transform_rgba8(
    width: u32,
    height: u32,
    rgba8: &[u8],
    flip_h: bool,
    flip_v: bool,
    rotation_quarters: u8,
) -> ([u32; 2], Vec<u8>) {
    let q = rotation_quarters % 4;
    if q == 0 && !flip_h && !flip_v {
        return ([width, height], rgba8.to_vec());
    }
    let Some(mut img) = RgbaImage::from_raw(width, height, rgba8.to_vec()) else {
        return ([width, height], rgba8.to_vec());
    };
    if flip_h {
        img = imageops::flip_horizontal(&img);
    }
    if flip_v {
        img = imageops::flip_vertical(&img);
    }
    let rotated = match q {
        1 => imageops::rotate90(&img),
        2 => imageops::rotate180(&img),
        3 => imageops::rotate270(&img),
        _ => img,
    };
    let out_dims = [rotated.width(), rotated.height()];
    (out_dims, rotated.into_raw())
}

/// Rotate raw RGBA8 pixels clockwise by `rotation_quarters * 90°` (`0..=3`).
pub fn rotate_rgba8_quarters(
    width: u32,
    height: u32,
    rgba8: &[u8],
    rotation_quarters: u8,
) -> ([u32; 2], Vec<u8>) {
    transform_rgba8(width, height, rgba8, false, false, rotation_quarters)
}

fn parse_jpeg_exif_orientation(bytes: &[u8]) -> Option<u8> {
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;
        // Start of Scan (SOS) or End of Image (EOI): stop before compressed entropy data
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        // Standalone markers without length
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        if marker == 0xE1
            && let Some(tiff) = payload.strip_prefix(b"Exif\0\0")
            && let Some(orient) = parse_tiff_orientation(tiff)
        {
            return Some(orient);
        }
        pos += seg_len;
    }
    None
}

fn parse_png_exif_orientation(bytes: &[u8]) -> Option<u8> {
    let mut pos = 8usize;
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        if chunk_type == b"IDAT" || chunk_type == b"IEND" {
            return None;
        }
        let data_end = data_start.checked_add(len)?;
        if data_end > bytes.len() {
            return None;
        }
        if chunk_type == b"eXIf" {
            let payload = &bytes[data_start..data_end];
            let tiff = payload.strip_prefix(b"Exif\0\0").unwrap_or(payload);
            return parse_tiff_orientation(tiff);
        }
        // Advance past chunk payload + 4-byte CRC
        pos = data_end.checked_add(4)?;
    }
    None
}

fn parse_tiff_orientation(tiff: &[u8]) -> Option<u8> {
    if tiff.len() < 8 {
        return None;
    }
    let little_endian = match &tiff[0..4] {
        b"II\x2a\x00" => true,
        b"MM\x00\x2a" => false,
        _ => return None,
    };
    let read_u16 = |off: usize| -> Option<u16> {
        let b = tiff.get(off..off + 2)?;
        Some(if little_endian {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let b = tiff.get(off..off + 4)?;
        Some(if little_endian {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };

    let ifd_offset = read_u32(4)? as usize;
    let count = read_u16(ifd_offset)? as usize;
    let entries_start = ifd_offset.checked_add(2)?;
    for i in 0..count.min(256) {
        let entry_off = entries_start.checked_add(i * 12)?;
        let tag = read_u16(entry_off)?;
        if tag == 0x0112 {
            let field_type = read_u16(entry_off + 2)?;
            // TIFF SHORT = 3
            if field_type != 3 {
                return None;
            }
            let val = read_u16(entry_off + 8)?;
            if (1..=8).contains(&val) {
                return Some(val as u8);
            }
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_tiff_orientation_le(orient: u16) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II\x2a\x00");
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset = 8
        tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
        tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation tag
        tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        tiff.extend_from_slice(&1u32.to_le_bytes()); // count = 1
        tiff.extend_from_slice(&orient.to_le_bytes()); // value
        tiff.extend_from_slice(&0u16.to_le_bytes()); // padding
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
        tiff
    }

    #[test]
    fn parses_jpeg_and_png_exif_orientations_and_rotates_pixels() {
        let tiff6 = build_tiff_orientation_le(6);

        // Synthetic JPEG with APP1 Exif
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff6.len()) as u16;
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff6);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        assert_eq!(parse_exif_orientation_bytes(&jpeg), 6);

        // Synthetic PNG with eXIf chunk
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&(tiff6.len() as u32).to_be_bytes());
        png.extend_from_slice(b"eXIf");
        png.extend_from_slice(&tiff6);
        png.extend_from_slice(&0u32.to_be_bytes()); // dummy CRC
        assert_eq!(parse_exif_orientation_bytes(&png), 6);

        // Verify 2x1 asymmetric image rotated 90 CW (orientation 6) -> 1x2
        let mut raw = RgbaImage::new(2, 1);
        raw.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        raw.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
        let oriented = apply_exif_orientation_rgba(raw, 6);
        assert_eq!(oriented.dimensions(), (1, 2));
        assert_eq!(oriented.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(oriented.get_pixel(0, 1).0, [0, 255, 0, 255]);
    }
}
