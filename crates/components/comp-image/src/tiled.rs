//! Multi-resolution LOD pyramid, seam-free `512×512` padded tile slicing, and low-RAM
//! streaming overview decoders across PNG (8/16-bit), TIFF (striped/tiled), JPEG (scaled iDCT /
//! RGB row downsample), QOI, BMP, TGA, PNM, Farbfeld, and vector SVG/SVGZ (`L2` — `0%` GUI).

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use image::RgbaImage;

use crate::{DecodeLimits, ImageCodecError, ImageFormatKind, check_dimensions, lazy_ffi};

pub const TILE_SIZE_PX: u32 = 512;
pub const TILE_GUARD_PX: u32 = 1;
pub const TILE_CONTENT_PX: u32 = TILE_SIZE_PX - 2 * TILE_GUARD_PX; // 510

#[derive(Debug, Clone)]
pub struct MipLevel {
    pub level: u8,
    pub width: u32,
    pub height: u32,
    pub rgba8: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct PaddedTileRgba {
    pub level: u8,
    pub tile_x: u32,
    pub tile_y: u32,
    /// Valid unpadded content dimensions inside the `512×512` backing (`1..=510`).
    pub content_width: u32,
    pub content_height: u32,
    /// Fixed `512 × 512 × 4` RGBA8 slice with `1 px` clamped edge guard border for uniform
    /// `glTexSubImage2D` GPU pool slot reuse and seam-free bilinear filtering.
    pub rgba8_512: Vec<u8>,
}

/// Reusable streaming box-downsample accumulator (`O(target_w × target_h)` scratch RAM regardless
/// of source megapixel count). Shared across PNG, TIFF, QOI, BMP, TGA, PNM, and Farbfeld streams.
pub struct OverviewAccumulator {
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    bins: Vec<[u64; 5]>,
}

impl OverviewAccumulator {
    pub fn new(src_w: u32, src_h: u32, target_max_edge: u32) -> Self {
        let cap = target_max_edge.clamp(64, 4096);
        let max_side = src_w.max(src_h).max(1);
        let scale = (f64::from(cap) / f64::from(max_side)).min(1.0);
        let dst_w = (f64::from(src_w) * scale).round().max(1.0) as u32;
        let dst_h = (f64::from(src_h) * scale).round().max(1.0) as u32;
        Self {
            src_w,
            src_h,
            dst_w,
            dst_h,
            bins: vec![[0u64; 5]; (dst_w as usize) * (dst_h as usize)],
        }
    }

    #[inline]
    fn map_y(&self, sy: u32) -> usize {
        ((u64::from(sy) * u64::from(self.dst_h)) / u64::from(self.src_h.max(1)))
            .min(u64::from(self.dst_h - 1)) as usize
    }

    #[inline]
    fn map_x(&self, sx: u32) -> usize {
        ((u64::from(sx) * u64::from(self.dst_w)) / u64::from(self.src_w.max(1)))
            .min(u64::from(self.dst_w - 1)) as usize
    }

    #[inline]
    pub fn add_pixel(&mut self, sx: u32, sy: u32, px: [u8; 4]) {
        if sx >= self.src_w || sy >= self.src_h {
            return;
        }
        let dy = self.map_y(sy);
        let dx = self.map_x(sx);
        let cell = &mut self.bins[dy * (self.dst_w as usize) + dx];
        cell[0] += u64::from(px[0]);
        cell[1] += u64::from(px[1]);
        cell[2] += u64::from(px[2]);
        cell[3] += u64::from(px[3]);
        cell[4] += 1;
    }

    pub fn add_row_channels(&mut self, sy: u32, data: &[u8], channels: usize) {
        if sy >= self.src_h {
            return;
        }
        let dy = self.map_y(sy);
        let row_off = dy * (self.dst_w as usize);
        let limit_x = self.src_w.min((data.len() / channels.max(1)) as u32);
        for sx in 0..limit_x {
            let dx = self.map_x(sx);
            let p = (sx as usize) * channels;
            let [r, g, b, a] = match channels {
                4 => [data[p], data[p + 1], data[p + 2], data[p + 3]],
                3 => [data[p], data[p + 1], data[p + 2], 255],
                2 => [data[p], data[p], data[p], data[p + 1]],
                _ => [data[p], data[p], data[p], 255],
            };
            let cell = &mut self.bins[row_off + dx];
            cell[0] += u64::from(r);
            cell[1] += u64::from(g);
            cell[2] += u64::from(b);
            cell[3] += u64::from(a);
            cell[4] += 1;
        }
    }

    pub fn add_rect_rgba_padded(
        &mut self,
        x0: u32,
        y0: u32,
        valid_w: u32,
        valid_h: u32,
        stride_px: u32,
        rgba: &[u8],
    ) {
        let rw = valid_w.min(self.src_w.saturating_sub(x0));
        let rh = valid_h.min(self.src_h.saturating_sub(y0));
        for ly in 0..rh {
            let sy = y0 + ly;
            let dy = self.map_y(sy);
            let dst_off = dy * (self.dst_w as usize);
            let src_row_start = (ly as usize) * (stride_px as usize) * 4;
            for lx in 0..rw {
                let off = src_row_start + (lx as usize) * 4;
                if off + 4 > rgba.len() {
                    break;
                }
                let dx = self.map_x(x0 + lx);
                let cell = &mut self.bins[dst_off + dx];
                cell[0] += u64::from(rgba[off]);
                cell[1] += u64::from(rgba[off + 1]);
                cell[2] += u64::from(rgba[off + 2]);
                cell[3] += u64::from(rgba[off + 3]);
                cell[4] += 1;
            }
        }
    }

    pub fn finish(self) -> Result<RgbaImage, ImageCodecError> {
        let mut rgba = Vec::with_capacity((self.dst_w as usize) * (self.dst_h as usize) * 4);
        for cell in self.bins {
            let cnt = cell[4].max(1);
            rgba.push((cell[0] / cnt) as u8);
            rgba.push((cell[1] / cnt) as u8);
            rgba.push((cell[2] / cnt) as u8);
            rgba.push((cell[3] / cnt) as u8);
        }
        RgbaImage::from_raw(self.dst_w, self.dst_h, rgba).ok_or_else(|| {
            ImageCodecError::CorruptImage("streamed overview buffer size mismatch".to_owned())
        })
    }
}

/// Box-filter downscale RGBA8 pixels by `2×` (`ceil(w/2) × ceil(h/2)`).
pub fn downsample_2x_rgba8(width: u32, height: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
    let dst_w = width.div_ceil(2).max(1);
    let dst_h = height.div_ceil(2).max(1);
    let row_stride = (width as usize) * 4;
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];

    for dy in 0..dst_h {
        let sy0 = (dy * 2).min(height - 1) as usize;
        let sy1 = (dy * 2 + 1).min(height - 1) as usize;
        for dx in 0..dst_w {
            let sx0 = (dx * 2).min(width - 1) as usize;
            let sx1 = (dx * 2 + 1).min(width - 1) as usize;

            let i00 = sy0 * row_stride + sx0 * 4;
            let i10 = sy0 * row_stride + sx1 * 4;
            let i01 = sy1 * row_stride + sx0 * 4;
            let i11 = sy1 * row_stride + sx1 * 4;

            let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            for c in 0..4 {
                let sum = u32::from(src[i00 + c])
                    + u32::from(src[i10 + c])
                    + u32::from(src[i01 + c])
                    + u32::from(src[i11 + c]);
                dst[di + c] = ((sum + 2) >> 2) as u8;
            }
        }
    }

    (dst_w, dst_h, dst)
}

/// Build mip pyramid levels `[0..=K]` from a full-resolution RGBA8 image until
/// `max(w, h) <= overview_max_edge` (at least 1 level).
pub fn build_mip_pyramid(
    base_width: u32,
    base_height: u32,
    base_rgba8: Arc<Vec<u8>>,
    overview_max_edge: u32,
) -> Vec<MipLevel> {
    let cap = overview_max_edge.clamp(256, 4096);
    let mut levels = Vec::with_capacity(6);
    levels.push(MipLevel {
        level: 0,
        width: base_width,
        height: base_height,
        rgba8: base_rgba8,
    });

    let mut cur_w = base_width;
    let mut cur_h = base_height;
    let mut lvl: u8 = 1;
    while cur_w.max(cur_h) > cap && cur_w > 2 && cur_h > 2 && lvl < 10 {
        let prev = levels.last().expect("base level present");
        let (nw, nh, down) = downsample_2x_rgba8(cur_w, cur_h, &prev.rgba8);
        levels.push(MipLevel {
            level: lvl,
            width: nw,
            height: nh,
            rgba8: Arc::new(down),
        });
        cur_w = nw;
        cur_h = nh;
        lvl += 1;
    }
    levels
}

/// Extract a uniform `512 × 512` tile (`510 × 510` content + `1 px` clamped neighbor border)
/// so neighboring tiles sample across seams without cracks at fractional zoom or DPI scales.
pub fn extract_padded_tile_rgba8(
    mip: &MipLevel,
    tile_x: u32,
    tile_y: u32,
) -> Option<PaddedTileRgba> {
    let start_x = tile_x.checked_mul(TILE_CONTENT_PX)?;
    let start_y = tile_y.checked_mul(TILE_CONTENT_PX)?;
    if start_x >= mip.width || start_y >= mip.height {
        return None;
    }

    let content_w = (mip.width - start_x).min(TILE_CONTENT_PX);
    let content_h = (mip.height - start_y).min(TILE_CONTENT_PX);
    let max_sx = (mip.width - 1) as i64;
    let max_sy = (mip.height - 1) as i64;
    let src_stride = (mip.width as usize) * 4;
    let tile_stride = (TILE_SIZE_PX as usize) * 4;

    let mut out = vec![0u8; (TILE_SIZE_PX as usize) * (TILE_SIZE_PX as usize) * 4];
    let sx_base = i64::from(start_x) - i64::from(TILE_GUARD_PX);
    let sy_base = i64::from(start_y) - i64::from(TILE_GUARD_PX);

    let copy_cols = (content_w + TILE_GUARD_PX * 2).min(TILE_SIZE_PX) as usize;
    for dy in 0..(content_h + TILE_GUARD_PX * 2).min(TILE_SIZE_PX) {
        let sy = (sy_base + i64::from(dy)).clamp(0, max_sy) as usize;
        let dst_row = &mut out[(dy as usize) * tile_stride..(dy as usize + 1) * tile_stride];
        let src_row = &mip.rgba8[sy * src_stride..(sy + 1) * src_stride];

        for dx in 0..copy_cols {
            let sx = (sx_base + dx as i64).clamp(0, max_sx) as usize;
            dst_row[dx * 4..dx * 4 + 4].copy_from_slice(&src_row[sx * 4..sx * 4 + 4]);
        }
        if copy_cols < TILE_SIZE_PX as usize {
            let edge_px = [
                dst_row[(copy_cols - 1) * 4],
                dst_row[(copy_cols - 1) * 4 + 1],
                dst_row[(copy_cols - 1) * 4 + 2],
                dst_row[(copy_cols - 1) * 4 + 3],
            ];
            for dx in copy_cols..TILE_SIZE_PX as usize {
                dst_row[dx * 4..dx * 4 + 4].copy_from_slice(&edge_px);
            }
        }
    }

    let filled_rows = (content_h + TILE_GUARD_PX * 2).min(TILE_SIZE_PX) as usize;
    if filled_rows < TILE_SIZE_PX as usize {
        let last_start = (filled_rows - 1) * tile_stride;
        let (head, tail) = out.split_at_mut(filled_rows * tile_stride);
        let template_row = &head[last_start..last_start + tile_stride];
        for chunk in tail.chunks_exact_mut(tile_stride) {
            chunk.copy_from_slice(template_row);
        }
    }

    Some(PaddedTileRgba {
        level: mip.level,
        tile_x,
        tile_y,
        content_width: content_w,
        content_height: content_h,
        rgba8_512: out,
    })
}

/// Stream a huge non-interlaced PNG (8-bit or 16-bit stripped to 8-bit) scanline-by-scanline
/// (`O(width)` scratch RAM) into a crisp downsampled overview (`<= target_max_edge`).
pub fn stream_png_overview(
    path: &Path,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let file = File::open(path).map_err(|e| ImageCodecError::Io {
        path: path.display().to_string(),
        reason: e.to_string(),
    })?;
    stream_png_reader_overview(BufReader::new(file), limits, target_max_edge)
}

pub fn stream_png_reader_overview<R: BufRead + Seek>(
    reader_in: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut decoder = png::Decoder::new(reader_in);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);

    let mut reader = decoder
        .read_info()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let (src_w, src_h, interlaced, out_ct, out_bd) = {
        let info = reader.info();
        let (ct, bd) = reader.output_color_type();
        (info.width, info.height, info.interlaced, ct, bd)
    };
    check_dimensions(src_w, src_h, limits)?;

    if interlaced || out_bd != png::BitDepth::Eight {
        return Ok(None);
    }

    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);
    let channels: usize = match out_ct {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb | png::ColorType::Indexed => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
    };

    let mut row_idx: u32 = 0;
    while let Some(row) = reader
        .next_row()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?
    {
        if row_idx >= src_h {
            break;
        }
        let data = row.data();
        if data.len() < (src_w as usize) * channels {
            break;
        }
        acc.add_row_channels(row_idx, data, channels);
        row_idx += 1;
    }

    Ok(Some((src_w, src_h, acc.finish()?)))
}

/// Stream a huge TIFF (striped OR tiled, U8/U16 RGB/RGBA/Gray/GrayAlpha/CMYK) chunk-by-chunk
/// (`O(chunk)` scratch RAM) into a compact overview (`<= target_max_edge`).
pub fn stream_tiff_reader_overview<R: Read + Seek>(
    reader_in: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut tiff_limits = tiff::decoder::Limits::default();
    tiff_limits.decoding_buffer_size = 128 * 1024 * 1024;
    tiff_limits.intermediate_buffer_size = 128 * 1024 * 1024;
    let mut dec = tiff::decoder::Decoder::new(reader_in)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?
        .with_limits(tiff_limits);

    let (src_w, src_h) = dec
        .dimensions()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    check_dimensions(src_w, src_h, limits)?;

    let color_type = dec
        .colortype()
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let chunk_type = dec.get_chunk_type();
    let (chunk_w, chunk_h) = dec.chunk_dimensions();
    if chunk_w == 0 || chunk_h == 0 {
        return Ok(None);
    }

    let chunk_count = match chunk_type {
        tiff::decoder::ChunkType::Strip => dec
            .strip_count()
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?,
        tiff::decoder::ChunkType::Tile => dec
            .tile_count()
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?,
    };
    if chunk_count == 0 {
        return Ok(None);
    }

    let tiles_across = match chunk_type {
        tiff::decoder::ChunkType::Strip => 1,
        tiff::decoder::ChunkType::Tile => src_w.div_ceil(chunk_w).max(1),
    };

    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);
    let mut chunk_rgba = Vec::<u8>::new();

    for c_idx in 0..chunk_count {
        let (x0, y0) = match chunk_type {
            tiff::decoder::ChunkType::Strip => (0, c_idx.saturating_mul(chunk_h)),
            tiff::decoder::ChunkType::Tile => (
                (c_idx % tiles_across).saturating_mul(chunk_w),
                (c_idx / tiles_across).saturating_mul(chunk_h),
            ),
        };
        if x0 >= src_w || y0 >= src_h {
            continue;
        }
        let (data_w, data_h) = dec.chunk_data_dimensions(c_idx);
        let decoded = match dec.read_chunk(c_idx) {
            Ok(d) => d,
            Err(_) => return Ok(None),
        };
        if !convert_tiff_chunk_to_rgba(color_type, &decoded, &mut chunk_rgba) {
            return Ok(None);
        }
        let stride_px = match chunk_type {
            tiff::decoder::ChunkType::Tile => chunk_w,
            tiff::decoder::ChunkType::Strip => data_w.max(1),
        };
        acc.add_rect_rgba_padded(x0, y0, data_w, data_h, stride_px, &chunk_rgba);
    }

    Ok(Some((src_w, src_h, acc.finish()?)))
}

fn convert_tiff_chunk_to_rgba(
    ct: tiff::ColorType,
    res: &tiff::decoder::DecodingResult,
    out: &mut Vec<u8>,
) -> bool {
    out.clear();
    match (ct, res) {
        (tiff::ColorType::RGBA(8), tiff::decoder::DecodingResult::U8(buf)) => {
            out.extend_from_slice(buf);
            true
        }
        (tiff::ColorType::RGB(8), tiff::decoder::DecodingResult::U8(buf)) => {
            out.reserve((buf.len() / 3) * 4);
            for rgb in buf.as_chunks::<3>().0 {
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            true
        }
        (tiff::ColorType::Gray(8), tiff::decoder::DecodingResult::U8(buf)) => {
            out.reserve(buf.len() * 4);
            for &g in buf {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            true
        }
        (tiff::ColorType::GrayA(8), tiff::decoder::DecodingResult::U8(buf)) => {
            out.reserve((buf.len() / 2) * 4);
            for ga in buf.as_chunks::<2>().0 {
                out.extend_from_slice(&[ga[0], ga[0], ga[0], ga[1]]);
            }
            true
        }
        (tiff::ColorType::CMYK(8), tiff::decoder::DecodingResult::U8(buf)) => {
            out.reserve((buf.len() / 4) * 4);
            for cmyk in buf.as_chunks::<4>().0 {
                let c = f32::from(cmyk[0]) / 255.0;
                let m = f32::from(cmyk[1]) / 255.0;
                let y = f32::from(cmyk[2]) / 255.0;
                let k = f32::from(cmyk[3]) / 255.0;
                let r = (255.0 * (1.0 - c) * (1.0 - k)).round() as u8;
                let g = (255.0 * (1.0 - m) * (1.0 - k)).round() as u8;
                let b = (255.0 * (1.0 - y) * (1.0 - k)).round() as u8;
                out.extend_from_slice(&[r, g, b, 255]);
            }
            true
        }
        (tiff::ColorType::RGBA(16), tiff::decoder::DecodingResult::U16(buf)) => {
            out.reserve(buf.len());
            for px in buf.as_chunks::<4>().0 {
                out.extend_from_slice(&[
                    (px[0] >> 8) as u8,
                    (px[1] >> 8) as u8,
                    (px[2] >> 8) as u8,
                    (px[3] >> 8) as u8,
                ]);
            }
            true
        }
        (tiff::ColorType::RGB(16), tiff::decoder::DecodingResult::U16(buf)) => {
            out.reserve((buf.len() / 3) * 4);
            for px in buf.as_chunks::<3>().0 {
                out.extend_from_slice(&[
                    (px[0] >> 8) as u8,
                    (px[1] >> 8) as u8,
                    (px[2] >> 8) as u8,
                    255,
                ]);
            }
            true
        }
        (tiff::ColorType::Gray(16), tiff::decoder::DecodingResult::U16(buf)) => {
            out.reserve(buf.len() * 4);
            for &g in buf {
                let v = (g >> 8) as u8;
                out.extend_from_slice(&[v, v, v, 255]);
            }
            true
        }
        _ => false,
    }
}

/// Stream QOI (`qoif`) opcodes directly from a buffered stream (`O(1)` pixel RAM!).
pub fn stream_qoi_reader_overview<R: Read>(
    mut r: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut hdr = [0u8; 14];
    r.read_exact(&mut hdr)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    if &hdr[0..4] != b"qoif" {
        return Ok(None);
    }
    let src_w = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    let src_h = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    check_dimensions(src_w, src_h, limits)?;

    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);
    let mut br = BufReader::with_capacity(64 * 1024, r);
    let mut index = [[0u8; 4]; 64];
    let mut px = [0u8, 0, 0, 255];
    let total_px = u64::from(src_w) * u64::from(src_h);
    let mut idx_px: u64 = 0;

    let read_u8 = |reader: &mut BufReader<R>| -> Result<u8, ImageCodecError> {
        let mut b = [0u8; 1];
        reader
            .read_exact(&mut b)
            .map_err(|e| ImageCodecError::CorruptImage(format!("truncated QOI stream: {e}")))?;
        Ok(b[0])
    };

    while idx_px < total_px {
        let b1 = read_u8(&mut br)?;
        let run = if b1 == 0xFE {
            px[0] = read_u8(&mut br)?;
            px[1] = read_u8(&mut br)?;
            px[2] = read_u8(&mut br)?;
            1u64
        } else if b1 == 0xFF {
            px[0] = read_u8(&mut br)?;
            px[1] = read_u8(&mut br)?;
            px[2] = read_u8(&mut br)?;
            px[3] = read_u8(&mut br)?;
            1u64
        } else {
            match b1 & 0xC0 {
                0x00 => {
                    px = index[(b1 & 0x3F) as usize];
                    1u64
                }
                0x40 => {
                    let dr = ((b1 >> 4) & 0x03).wrapping_sub(2);
                    let dg = ((b1 >> 2) & 0x03).wrapping_sub(2);
                    let db = (b1 & 0x03).wrapping_sub(2);
                    px[0] = px[0].wrapping_add(dr);
                    px[1] = px[1].wrapping_add(dg);
                    px[2] = px[2].wrapping_add(db);
                    1u64
                }
                0x80 => {
                    let b2 = read_u8(&mut br)?;
                    let vg = (b1 & 0x3F).wrapping_sub(32);
                    let dr_dg = ((b2 >> 4) & 0x0F).wrapping_sub(8);
                    let db_dg = (b2 & 0x0F).wrapping_sub(8);
                    px[0] = px[0].wrapping_add(vg).wrapping_add(dr_dg);
                    px[1] = px[1].wrapping_add(vg);
                    px[2] = px[2].wrapping_add(vg).wrapping_add(db_dg);
                    1u64
                }
                _ => u64::from(b1 & 0x3F) + 1,
            }
        };

        let hash = (usize::from(px[0]) * 3
            + usize::from(px[1]) * 5
            + usize::from(px[2]) * 7
            + usize::from(px[3]) * 11)
            & 63;
        index[hash] = px;

        let count = run.min(total_px - idx_px);
        for _ in 0..count {
            let sx = (idx_px % u64::from(src_w)) as u32;
            let sy = (idx_px / u64::from(src_w)) as u32;
            acc.add_pixel(sx, sy, px);
            idx_px += 1;
        }
    }

    Ok(Some((src_w, src_h, acc.finish()?)))
}

/// Stream uncompressed 24-bit or 32-bit BI_RGB BMP scanline-by-scanline (`O(width)` RAM).
pub fn stream_bmp_reader_overview<R: Read + Seek>(
    mut r: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut fh = [0u8; 54];
    r.read_exact(&mut fh)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    if &fh[0..2] != b"BM" {
        return Ok(None);
    }
    let data_off = u32::from_le_bytes([fh[10], fh[11], fh[12], fh[13]]) as u64;
    let dib_sz = u32::from_le_bytes([fh[14], fh[15], fh[16], fh[17]]);
    if dib_sz < 40 {
        return Ok(None);
    }
    let raw_w = i32::from_le_bytes([fh[18], fh[19], fh[20], fh[21]]);
    let raw_h = i32::from_le_bytes([fh[22], fh[23], fh[24], fh[25]]);
    let planes = u16::from_le_bytes([fh[26], fh[27]]);
    let bpp = u16::from_le_bytes([fh[28], fh[29]]);
    let comp = u32::from_le_bytes([fh[30], fh[31], fh[32], fh[33]]);
    if raw_w <= 0 || raw_h == 0 || planes != 1 || (bpp != 24 && bpp != 32) {
        return Ok(None);
    }
    let mut shifts: Option<[u32; 4]> = None;
    if comp == 3 && bpp == 32 && dib_sz >= 52 {
        // BITMAPV3/V4/V5 bitfields masks immediately follow the 40-byte BITMAPINFOHEADER.
        let mut masks_raw = [0u8; 16];
        let mask_len = if dib_sz >= 56 { 16 } else { 12 };
        r.read_exact(&mut masks_raw[..mask_len])
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
        let r_m = u32::from_le_bytes([masks_raw[0], masks_raw[1], masks_raw[2], masks_raw[3]]);
        let g_m = u32::from_le_bytes([masks_raw[4], masks_raw[5], masks_raw[6], masks_raw[7]]);
        let b_m = u32::from_le_bytes([masks_raw[8], masks_raw[9], masks_raw[10], masks_raw[11]]);
        let a_m = if mask_len == 16 {
            u32::from_le_bytes([masks_raw[12], masks_raw[13], masks_raw[14], masks_raw[15]])
        } else {
            0
        };
        if r_m.count_ones() == 8
            && g_m.count_ones() == 8
            && b_m.count_ones() == 8
            && (a_m == 0 || a_m.count_ones() == 8)
        {
            shifts = Some([
                r_m.trailing_zeros(),
                g_m.trailing_zeros(),
                b_m.trailing_zeros(),
                if a_m == 0 { 32 } else { a_m.trailing_zeros() },
            ]);
        } else {
            return Ok(None);
        }
    } else if comp != 0 {
        return Ok(None);
    }
    let src_w = raw_w as u32;
    let top_down = raw_h < 0;
    let src_h = raw_h.unsigned_abs();
    check_dimensions(src_w, src_h, limits)?;

    r.seek(SeekFrom::Start(data_off))
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;

    let row_bytes_unpadded = (src_w as usize) * usize::from(bpp / 8);
    let stride = (row_bytes_unpadded + 3) & !3;
    let mut row_buf = vec![0u8; stride];
    let mut rgba_row = vec![0u8; (src_w as usize) * 4];
    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);

    for row in 0..src_h {
        r.read_exact(&mut row_buf)
            .map_err(|e| ImageCodecError::CorruptImage(format!("truncated BMP scanline: {e}")))?;
        let sy = if top_down { row } else { src_h - 1 - row };
        if bpp == 24 {
            for (x, bgr) in row_buf[..row_bytes_unpadded]
                .as_chunks::<3>()
                .0
                .iter()
                .enumerate()
            {
                rgba_row[x * 4..x * 4 + 4].copy_from_slice(&[bgr[2], bgr[1], bgr[0], 255]);
            }
        } else if let Some([rs, gs, bs, as_]) = shifts {
            for (x, px) in row_buf[..row_bytes_unpadded]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
            {
                let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                let r = ((v >> rs) & 0xFF) as u8;
                let g = ((v >> gs) & 0xFF) as u8;
                let b = ((v >> bs) & 0xFF) as u8;
                let a = if as_ >= 32 {
                    255
                } else {
                    ((v >> as_) & 0xFF) as u8
                };
                rgba_row[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        } else {
            for (x, bgra) in row_buf[..row_bytes_unpadded]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
            {
                rgba_row[x * 4..x * 4 + 4].copy_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
            }
        }
        acc.add_row_channels(sy, &rgba_row, 4);
    }

    Ok(Some((src_w, src_h, acc.finish()?)))
}

/// Stream Farbfeld (`farbfeld`) 16-bit BE RGBA scanline-by-scanline (`O(width)` RAM).
pub fn stream_farbfeld_reader_overview<R: Read>(
    mut r: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut hdr = [0u8; 16];
    r.read_exact(&mut hdr)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    if &hdr[0..8] != b"farbfeld" {
        return Ok(None);
    }
    let src_w = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    let src_h = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
    check_dimensions(src_w, src_h, limits)?;

    let mut raw_row = vec![0u8; (src_w as usize) * 8];
    let mut rgba_row = vec![0u8; (src_w as usize) * 4];
    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);
    for sy in 0..src_h {
        r.read_exact(&mut raw_row)
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
        for (x, px) in raw_row.as_chunks::<8>().0.iter().enumerate() {
            rgba_row[x * 4] = px[0];
            rgba_row[x * 4 + 1] = px[2];
            rgba_row[x * 4 + 2] = px[4];
            rgba_row[x * 4 + 3] = px[6];
        }
        acc.add_row_channels(sy, &rgba_row, 4);
    }
    Ok(Some((src_w, src_h, acc.finish()?)))
}

/// Stream binary PNM (`P5` gray / `P6` RGB 8-bit) scanline-by-scanline (`O(width)` RAM).
pub fn stream_pnm_reader_overview<R: BufRead>(
    mut r: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut hdr_buf = Vec::with_capacity(256);
    let mut b = [0u8; 1];
    let mut tokens = 0usize;
    let mut in_comment = false;
    let mut in_token = false;
    while hdr_buf.len() < 4096 {
        if r.read(&mut b)
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?
            == 0
        {
            break;
        }
        let ch = b[0];
        hdr_buf.push(ch);
        if in_comment {
            if ch == b'\n' {
                in_comment = false;
            }
            continue;
        }
        if ch == b'#' && !in_token {
            in_comment = true;
            continue;
        }
        if ch.is_ascii_whitespace() {
            if in_token {
                in_token = false;
                tokens += 1;
                if tokens == 4 {
                    break;
                }
            }
        } else {
            in_token = true;
        }
    }
    let Ok((magic, src_w, src_h, maxval, _)) = crate::container::parse_pnm_header(&hdr_buf) else {
        return Ok(None);
    };
    if maxval > 255 {
        return Ok(None);
    }
    check_dimensions(src_w, src_h, limits)?;

    let channels = if &magic == b"P6" { 3 } else { 1 };
    let mut row_buf = vec![0u8; (src_w as usize) * channels];
    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);
    for sy in 0..src_h {
        r.read_exact(&mut row_buf)
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
        acc.add_row_channels(sy, &row_buf, channels);
    }
    Ok(Some((src_w, src_h, acc.finish()?)))
}

/// Stream uncompressed (`type 2`) or RLE-compressed (`type 10`) 24/32-bit TGA scanline-by-scanline (`O(width)` RAM).
pub fn stream_tga_reader_overview<R: Read + Seek>(
    mut r: R,
    limits: &DecodeLimits,
    target_max_edge: u32,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let mut hdr = [0u8; 18];
    r.read_exact(&mut hdr)
        .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    let id_len = hdr[0] as usize;
    let color_map_type = hdr[1];
    let image_type = hdr[2];
    let src_w = u32::from(u16::from_le_bytes([hdr[12], hdr[13]]));
    let src_h = u32::from(u16::from_le_bytes([hdr[14], hdr[15]]));
    let bpp = hdr[16];
    let desc = hdr[17];
    if color_map_type != 0 || (image_type != 2 && image_type != 10) || (bpp != 24 && bpp != 32) {
        return Ok(None);
    }
    check_dimensions(src_w, src_h, limits)?;
    if id_len > 0 {
        r.seek(SeekFrom::Current(id_len as i64))
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
    }

    let top_down = (desc & 0x20) != 0;
    let bytes_pp = usize::from(bpp / 8);
    let mut rgba_row = vec![0u8; (src_w as usize) * 4];
    let mut acc = OverviewAccumulator::new(src_w, src_h, target_max_edge);

    if image_type == 2 {
        let row_bytes = (src_w as usize) * bytes_pp;
        let mut row_buf = vec![0u8; row_bytes];
        for row in 0..src_h {
            r.read_exact(&mut row_buf)
                .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
            let sy = if top_down { row } else { src_h - 1 - row };
            if bpp == 24 {
                for (x, bgr) in row_buf.as_chunks::<3>().0.iter().enumerate() {
                    rgba_row[x * 4..x * 4 + 4].copy_from_slice(&[bgr[2], bgr[1], bgr[0], 255]);
                }
            } else {
                for (x, bgra) in row_buf.as_chunks::<4>().0.iter().enumerate() {
                    rgba_row[x * 4..x * 4 + 4]
                        .copy_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
                }
            }
            acc.add_row_channels(sy, &rgba_row, 4);
        }
    } else {
        let mut br = BufReader::with_capacity(64 * 1024, r);
        let read_px =
            |reader: &mut BufReader<R>, buf: &mut [u8]| -> Result<[u8; 4], ImageCodecError> {
                reader.read_exact(buf).map_err(|e| {
                    ImageCodecError::CorruptImage(format!("truncated TGA RLE: {e}"))
                })?;
                Ok(if buf.len() == 3 {
                    [buf[2], buf[1], buf[0], 255]
                } else {
                    [buf[2], buf[1], buf[0], buf[3]]
                })
            };
        let mut raw_px = [0u8; 4];
        let mut row = 0u32;
        let mut col = 0u32;
        let total_px = u64::from(src_w) * u64::from(src_h);
        let mut done_px = 0u64;
        while done_px < total_px {
            let mut pkt = [0u8; 1];
            br.read_exact(&mut pkt)
                .map_err(|e| ImageCodecError::CorruptImage(format!("truncated TGA pkt: {e}")))?;
            let is_rle = (pkt[0] & 0x80) != 0;
            let count = u64::from(pkt[0] & 0x7F) + 1;
            let mut rle_px = [0u8; 4];
            if is_rle {
                rle_px = read_px(&mut br, &mut raw_px[..bytes_pp])?;
            }
            for _ in 0..count {
                if done_px >= total_px {
                    break;
                }
                let px = if is_rle {
                    rle_px
                } else {
                    read_px(&mut br, &mut raw_px[..bytes_pp])?
                };
                rgba_row[(col as usize) * 4..(col as usize) * 4 + 4].copy_from_slice(&px);
                col += 1;
                done_px += 1;
                if col == src_w {
                    let sy = if top_down { row } else { src_h - 1 - row };
                    acc.add_row_channels(sy, &rgba_row, 4);
                    col = 0;
                    row += 1;
                }
            }
        }
    }
    Ok(Some((src_w, src_h, acc.finish()?)))
}

/// Dispatch low-RAM streaming overview decoding across PNG and supported non-PNG formats
/// from a file path, avoiding full-frame RAM allocations when `raw_bytes > ram_budget_bytes`.
pub fn stream_file_overview(
    path: &Path,
    format: ImageFormatKind,
    limits: &DecodeLimits,
    target_max_edge: u32,
    ram_budget_bytes: u64,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    let open_buf = || -> Result<BufReader<File>, ImageCodecError> {
        let f = File::open(path).map_err(|e| ImageCodecError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        Ok(BufReader::new(f))
    };

    match format {
        ImageFormatKind::Png => stream_png_reader_overview(open_buf()?, limits, target_max_edge),
        ImageFormatKind::Tiff => stream_tiff_reader_overview(open_buf()?, limits, target_max_edge),
        ImageFormatKind::Qoi => stream_qoi_reader_overview(open_buf()?, limits, target_max_edge),
        ImageFormatKind::Bmp => stream_bmp_reader_overview(open_buf()?, limits, target_max_edge),
        ImageFormatKind::Tga => stream_tga_reader_overview(open_buf()?, limits, target_max_edge),
        ImageFormatKind::Pnm => stream_pnm_reader_overview(open_buf()?, limits, target_max_edge),
        ImageFormatKind::Farbfeld => {
            stream_farbfeld_reader_overview(open_buf()?, limits, target_max_edge)
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Svg => {
            let is_gz = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svgz"));
            let (sw, sh, img) =
                crate::extended::decode_svg(path, is_gz, limits, Some(target_max_edge))?;
            Ok(Some((sw, sh, img)))
        }
        ImageFormatKind::Jpeg => {
            let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
                path: path.display().to_string(),
                reason: e.to_string(),
            })?;
            stream_jpeg_bytes_overview(&bytes, limits, target_max_edge, ram_budget_bytes)
        }
        _ => Ok(None),
    }
}

/// Dispatch low-RAM streaming overview decoding across in-memory bytes (for `.cbz` / `.zip` entries).
pub fn stream_bytes_overview(
    bytes: &[u8],
    format: ImageFormatKind,
    is_svgz: bool,
    limits: &DecodeLimits,
    target_max_edge: u32,
    ram_budget_bytes: u64,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    match format {
        ImageFormatKind::Png => {
            stream_png_reader_overview(Cursor::new(bytes), limits, target_max_edge)
        }
        ImageFormatKind::Tiff => {
            stream_tiff_reader_overview(Cursor::new(bytes), limits, target_max_edge)
        }
        ImageFormatKind::Qoi => {
            stream_qoi_reader_overview(Cursor::new(bytes), limits, target_max_edge)
        }
        ImageFormatKind::Bmp => {
            stream_bmp_reader_overview(Cursor::new(bytes), limits, target_max_edge)
        }
        ImageFormatKind::Tga => {
            stream_tga_reader_overview(Cursor::new(bytes), limits, target_max_edge)
        }
        ImageFormatKind::Pnm => {
            stream_pnm_reader_overview(BufReader::new(Cursor::new(bytes)), limits, target_max_edge)
        }
        ImageFormatKind::Farbfeld => {
            stream_farbfeld_reader_overview(Cursor::new(bytes), limits, target_max_edge)
        }
        #[cfg(feature = "extended-formats")]
        ImageFormatKind::Svg => {
            let (sw, sh, img) =
                crate::extended::decode_svg_bytes(bytes, is_svgz, limits, Some(target_max_edge))?;
            Ok(Some((sw, sh, img)))
        }
        ImageFormatKind::Jpeg => {
            stream_jpeg_bytes_overview(bytes, limits, target_max_edge, ram_budget_bytes)
        }
        _ => Ok(None),
    }
}

fn stream_jpeg_bytes_overview(
    bytes: &[u8],
    limits: &DecodeLimits,
    target_max_edge: u32,
    ram_budget_bytes: u64,
) -> Result<Option<(u32, u32, RgbaImage)>, ImageCodecError> {
    if let Some(res) =
        lazy_ffi::decode_jpeg_scaled_libturbojpeg(bytes, limits, target_max_edge, ram_budget_bytes)
    {
        let (orig_w, orig_h, scaled_img) = res?;
        let (sw, sh) = scaled_img.dimensions();
        if sw.max(sh) <= target_max_edge.clamp(64, 4096) {
            return Ok(Some((orig_w, orig_h, scaled_img)));
        }
        let mut acc = OverviewAccumulator::new(sw, sh, target_max_edge);
        let raw = scaled_img.as_raw();
        for sy in 0..sh {
            let off = (sy as usize) * (sw as usize) * 4;
            acc.add_row_channels(sy, &raw[off..off + (sw as usize) * 4], 4);
        }
        return Ok(Some((orig_w, orig_h, acc.finish()?)));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{encode_jpeg_rgb8, encode_png_rgba8};
    use image::DynamicImage;

    #[test]
    fn mip_pyramid_and_padded_tile_preserve_guard_borders_and_bounds() {
        let w = 2400u32;
        let h = 1200u32;
        let mut raw = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                raw[i] = (x % 256) as u8;
                raw[i + 1] = (y % 256) as u8;
                raw[i + 2] = 180;
                raw[i + 3] = 255;
            }
        }
        let pyramid = build_mip_pyramid(w, h, Arc::new(raw), 1024);
        assert!(pyramid.len() >= 3);
        let overview = pyramid.last().unwrap();
        assert!(overview.width.max(overview.height) <= 1024);

        let tx = w / TILE_CONTENT_PX;
        let ty = h / TILE_CONTENT_PX;
        let tile = extract_padded_tile_rgba8(&pyramid[0], tx, ty).unwrap();
        assert_eq!(tile.rgba8_512.len(), 512 * 512 * 4);
        assert_eq!(tile.content_width, w - tx * TILE_CONTENT_PX);
        assert_eq!(tile.content_height, h - ty * TILE_CONTENT_PX);
    }

    #[test]
    fn streams_large_png_and_non_png_formats_with_tiny_scratch_ram() {
        let dir = std::env::temp_dir().join(format!("comp-image-stream-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let w = 1200u32;
        let h = 800u32;
        let rgba = [20u8, 160, 220, 255].repeat((w as usize) * (h as usize));
        let png_path = dir.join("big.png");
        fs::write(&png_path, encode_png_rgba8(w, h, &rgba).unwrap()).unwrap();

        let (sw, sh, ov) = stream_png_overview(&png_path, &DecodeLimits::default(), 300)
            .unwrap()
            .expect("png stream overview");
        assert_eq!((sw, sh), (w, h));
        assert_eq!(ov.width().max(ov.height()), 300);
        assert_eq!(ov.get_pixel(10, 10).0, [20, 160, 220, 255]);

        // Non-PNG: TIFF, BMP, QOI, TGA, Farbfeld, JPEG (via libturbojpeg scaled decode)
        let dyn_img = DynamicImage::ImageRgba8(RgbaImage::from_raw(w, h, rgba.clone()).unwrap());
        for (ext, fmt) in [
            ("tiff", ImageFormatKind::Tiff),
            ("bmp", ImageFormatKind::Bmp),
            ("qoi", ImageFormatKind::Qoi),
            ("tga", ImageFormatKind::Tga),
            ("ff", ImageFormatKind::Farbfeld),
        ] {
            let p = dir.join(format!("big.{ext}"));
            if fmt == ImageFormatKind::Farbfeld {
                DynamicImage::ImageRgba16(dyn_img.to_rgba16())
                    .save(&p)
                    .unwrap();
            } else {
                dyn_img.save(&p).unwrap();
            }
            let (fw, fh, fov) =
                stream_file_overview(&p, fmt, &DecodeLimits::default(), 300, 64 * 1024 * 1024)
                    .unwrap()
                    .unwrap_or_else(|| panic!("expected streaming overview for {ext}"));
            assert_eq!((fw, fh), (w, h));
            assert_eq!(fov.width().max(fov.height()), 300);
            assert_eq!(fov.get_pixel(10, 10).0, [20, 160, 220, 255]);
        }

        // JPEG streaming under tight RAM budget (< raw RGBA 3.84 MiB!)
        let jpg_path = dir.join("big.jpg");
        let rgb = [30u8, 180, 90].repeat((w as usize) * (h as usize));
        fs::write(&jpg_path, encode_jpeg_rgb8(w, h, &rgb, 90).unwrap()).unwrap();
        let (jw, jh, jov) = stream_file_overview(
            &jpg_path,
            ImageFormatKind::Jpeg,
            &DecodeLimits::default(),
            300,
            1024 * 1024,
        )
        .unwrap()
        .expect("jpeg scaled streaming overview");
        assert_eq!((jw, jh), (w, h));
        assert!(jov.width().max(jov.height()) <= 300);

        let _ = fs::remove_dir_all(&dir);
    }
}
