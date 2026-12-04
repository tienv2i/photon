//! Deterministic CPU reference W3C Compositing & Blending Level 1 (Straight / Unpremultiplied RGBA8).
//!
//! Pure Rust, zero GPU dependency — shared identically by `editor-headless`, golden unit tests,
//! the Milestone 9D incremental tile compositor, and Milestone 9E ORA/flat export.

use editor_protocol::{AdjustmentSpec, BlendMode};

use crate::document::{Layer, LayerContent};
use crate::filters::CompiledAdjustment;
use crate::tile::{CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord, TiledMask, TiledSurface};

const INV_255: f32 = 1.0 / 255.0;

#[inline]
pub fn blend_channel(mode: BlendMode, dst: f32, src: f32) -> f32 {
    match mode {
        BlendMode::Normal => src,
        BlendMode::Multiply => dst * src,
        BlendMode::Screen => 1.0 - (1.0 - dst) * (1.0 - src),
        BlendMode::Overlay => {
            if dst < 0.5 {
                2.0 * dst * src
            } else {
                1.0 - 2.0 * (1.0 - dst) * (1.0 - src)
            }
        }
        BlendMode::Darken => dst.min(src),
        BlendMode::Lighten => dst.max(src),
        BlendMode::Difference => (dst - src).abs(),
    }
}

/// Composites a single straight RGBA8 source pixel over a straight RGBA8 destination pixel.
#[inline]
pub fn composite_pixel_straight(
    dst: [u8; 4],
    src: [u8; 4],
    opacity: f32,
    mask_alpha: u8,
    clip_alpha: u8,
    mode: BlendMode,
) -> [u8; 4] {
    if src[3] == 0 || mask_alpha == 0 || clip_alpha == 0 || opacity <= 1e-5 {
        return dst;
    }
    let sa = (f32::from(src[3]) / 255.0)
        * opacity.clamp(0.0, 1.0)
        * (f32::from(mask_alpha) / 255.0)
        * (f32::from(clip_alpha) / 255.0);
    if sa <= 1e-5 {
        return dst;
    }

    let da = f32::from(dst[3]) / 255.0;
    if da <= 1e-5 && mode == BlendMode::Normal {
        return [
            src[0],
            src[1],
            src[2],
            (sa * 255.0).round().clamp(0.0, 255.0) as u8,
        ];
    }

    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        return [0, 0, 0, 0];
    }

    let inv_sa = 1.0 - sa;
    let inv_da = 1.0 - da;
    let mut out = [0u8; 4];
    for c in 0..3 {
        let sc = f32::from(src[c]) / 255.0;
        let dc = f32::from(dst[c]) / 255.0;
        let blended = blend_channel(mode, dc, sc);
        let c_eff = inv_da * sc + da * blended;
        let oc = (sa * c_eff + inv_sa * da * dc) / out_a;
        out[c] = (oc * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    out
}

/// Finds the effective clipping base layer index for a clipped layer at `idx`.
/// Returns `None` if no preceding visible unclipped base layer exists (in which case the clipped
/// layer contributes 0 alpha, matching legacy `photon-image`).
pub(crate) fn find_clip_base_index(layers: &[Layer], idx: usize) -> Option<usize> {
    let mut i = idx;
    while i > 0 {
        i -= 1;
        let cand = &layers[i];
        if !cand.meta.clipped_to_below {
            if cand.meta.visible && cand.meta.effective_opacity() > 1e-4 {
                return Some(i);
            }
            return None;
        }
    }
    None
}

/// Fast inline Straight-RGBA8 Normal blend when `sa` is already computed (`0.0 < sa <= 1.0`) and `dst[3] > 0`.
#[inline(always)]
pub(crate) fn blend_normal_straight_fast(dst: &mut [u8; 4], src: [u8; 4], sa: f32) {
    let da = f32::from(dst[3]) * INV_255;
    let inv_sa = 1.0 - sa;
    let out_a = sa + da * inv_sa;
    if out_a <= 1e-6 {
        *dst = [0, 0, 0, 0];
        return;
    }
    let inv_out_a = 1.0 / out_a;
    let w_src = sa * inv_out_a;
    let w_dst = (inv_sa * da) * inv_out_a;
    dst[0] = (f32::from(src[0]) * w_src + f32::from(dst[0]) * w_dst)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[1] = (f32::from(src[1]) * w_src + f32::from(dst[1]) * w_dst)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[2] = (f32::from(src[2]) * w_src + f32::from(dst[2]) * w_dst)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Fast inline Straight-RGBA8 general blend mode when `sa` is already computed (`0.0 < sa <= 1.0`).
#[inline(always)]
pub(crate) fn blend_mode_straight_fast(dst: &mut [u8; 4], src: [u8; 4], sa: f32, mode: BlendMode) {
    let da = f32::from(dst[3]) * INV_255;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        *dst = [0, 0, 0, 0];
        return;
    }
    let inv_sa = 1.0 - sa;
    let inv_da = 1.0 - da;
    let inv_out_a = 1.0 / out_a;
    let da_inv_sa = inv_sa * da;
    for c in 0..3 {
        let sc = f32::from(src[c]) * INV_255;
        let dc = f32::from(dst[c]) * INV_255;
        let blended = blend_channel(mode, dc, sc);
        let c_eff = inv_da * sc + da * blended;
        let oc = (sa * c_eff + da_inv_sa * dc) * inv_out_a;
        dst[c] = (oc * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Scanline-cached tile reader for `TiledMask` (at most 1 HashMap lookup per 256 pixels).
struct CachedMaskReader<'a> {
    mask: &'a TiledMask,
    default_val: u8,
    cached_coord: Option<TileCoord>,
    cached_data: Option<&'a [u8]>,
}

impl<'a> CachedMaskReader<'a> {
    #[inline]
    fn new(mask: &'a TiledMask) -> Self {
        Self {
            mask,
            default_val: mask.default_value(),
            cached_coord: None,
            cached_data: None,
        }
    }

    #[inline(always)]
    fn get_alpha(&mut self, lx: i64, ly: i64) -> u8 {
        let tx = lx.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty = ly.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let coord = TileCoord::new(tx, ty);
        if self.cached_coord != Some(coord) {
            self.cached_coord = Some(coord);
            self.cached_data = self.mask.get_tile(coord).map(|e| e.data.as_slice());
        }
        match self.cached_data {
            Some(buf) => {
                let x = lx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
                let y = ly.rem_euclid(CPU_TILE_SIZE_I64) as usize;
                buf[y * (CPU_TILE_SIZE as usize) + x]
            }
            None => self.default_val,
        }
    }
}

/// Scanline-cached effective-alpha reader for a clipping base layer.
struct CachedClipBaseReader<'a> {
    surf: &'a TiledSurface,
    off_x: i64,
    off_y: i64,
    opacity: f32,
    mask: Option<(CachedMaskReader<'a>, i64, i64)>,
    cached_coord: Option<TileCoord>,
    cached_data: Option<&'a [u8]>,
}

impl<'a> CachedClipBaseReader<'a> {
    fn new(base: &'a Layer) -> Option<Self> {
        let surf = base.render_surface()?;
        let mask = if base.meta.mask_enabled {
            base.mask.as_ref().map(|m| {
                (
                    CachedMaskReader::new(m),
                    i64::from(base.meta.mask_offset_x),
                    i64::from(base.meta.mask_offset_y),
                )
            })
        } else {
            None
        };
        Some(Self {
            surf,
            off_x: i64::from(base.meta.offset_x),
            off_y: i64::from(base.meta.offset_y),
            opacity: base.meta.effective_opacity(),
            mask,
            cached_coord: None,
            cached_data: None,
        })
    }

    #[inline(always)]
    fn get_alpha(&mut self, cx: i64, cy: i64) -> u8 {
        let lx = cx - self.off_x;
        let ly = cy - self.off_y;
        let tx = lx.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty = ly.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let coord = TileCoord::new(tx, ty);
        if self.cached_coord != Some(coord) {
            self.cached_coord = Some(coord);
            self.cached_data = self.surf.get_tile(coord).map(|e| e.data.as_slice());
        }
        let Some(buf) = self.cached_data else {
            return 0;
        };
        let x = lx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let y = ly.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let src_a = buf[(y * (CPU_TILE_SIZE as usize) + x) * 4 + 3];
        if src_a == 0 {
            return 0;
        }
        let mask_a = match &mut self.mask {
            Some((mr, mx, my)) => mr.get_alpha(cx - *mx, cy - *my),
            None => 255,
        };
        if mask_a == 0 {
            return 0;
        }
        let eff = (f32::from(src_a) * INV_255) * self.opacity * (f32::from(mask_a) * INV_255);
        (eff * 255.0).round().clamp(0.0, 255.0) as u8
    }
}

/// Composites a single raster layer onto an already-initialized `out_rgba` buffer for canvas rect
/// `[rect_x0..rect_x0+w, rect_y0..rect_y0+h]` using tile-aligned scanline blitting (0 HashMap
/// lookups in the inner pixel loop).
#[allow(clippy::too_many_arguments)]
pub fn composite_single_layer_onto(
    layer: &Layer,
    clip_base: Option<&Layer>,
    rect_x0: i64,
    rect_y0: i64,
    w: u32,
    h: u32,
    out_rgba: &mut [u8],
) {
    if !layer.meta.visible || layer.meta.effective_opacity() <= 1e-5 {
        return;
    }
    if let LayerContent::Adjustment(spec) = &layer.content {
        composite_adjustment_layer_onto(
            layer, spec, clip_base, rect_x0, rect_y0, w, h, 0, out_rgba,
        );
        return;
    }
    let Some(surf) = layer.render_surface() else {
        return;
    };
    let Some([bx0, by0, bx1, by1]) =
        surf.canvas_bounds_px(layer.meta.offset_x, layer.meta.offset_y)
    else {
        return;
    };
    let rect_x1 = rect_x0 + i64::from(w);
    let rect_y1 = rect_y0 + i64::from(h);
    let ix0 = rect_x0.max(i64::from(bx0));
    let iy0 = rect_y0.max(i64::from(by0));
    let ix1 = rect_x1.min(i64::from(bx1));
    let iy1 = rect_y1.min(i64::from(by1));
    if ix0 >= ix1 || iy0 >= iy1 {
        return;
    }

    let opacity = layer.meta.effective_opacity();
    let opacity_is_one = opacity >= 1.0 - 1e-5;
    let mode = layer.meta.blend_mode;
    let off_x = i64::from(layer.meta.offset_x);
    let off_y = i64::from(layer.meta.offset_y);
    let mask_opt = if layer.meta.mask_enabled {
        layer.mask.as_ref()
    } else {
        None
    };
    let mask_off_x = i64::from(layer.meta.mask_offset_x);
    let mask_off_y = i64::from(layer.meta.mask_offset_y);
    let stride = (w as usize) * 4;
    let tile_side = CPU_TILE_SIZE as usize;

    let lx0 = ix0 - off_x;
    let ly0 = iy0 - off_y;
    let lx1 = ix1 - off_x;
    let ly1 = iy1 - off_y;
    let tx0 = lx0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let ty0 = ly0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let tx1 = (lx1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
    let ty1 = (ly1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;

    let blend_if = layer.meta.blend_if_ranges();

    if mask_opt.is_none() && clip_base.is_none() && blend_if.is_none() {
        // Fast path: no mask, no clipping — direct tile slice scanline blitting
        for ty in ty0..=ty1 {
            let tile_cy0 = i64::from(ty) * CPU_TILE_SIZE_I64 + off_y;
            let sub_cy0 = iy0.max(tile_cy0);
            let sub_cy1 = iy1.min(tile_cy0 + CPU_TILE_SIZE_I64);
            for tx in tx0..=tx1 {
                let Some(src_tile) = surf.get_tile(TileCoord::new(tx, ty)) else {
                    continue;
                };
                let src_data = src_tile.data.as_slice();
                let tile_cx0 = i64::from(tx) * CPU_TILE_SIZE_I64 + off_x;
                let sub_cx0 = ix0.max(tile_cx0);
                let sub_cx1 = ix1.min(tile_cx0 + CPU_TILE_SIZE_I64);
                let count = (sub_cx1 - sub_cx0) as usize;
                let src_col0 = (sub_cx0 - tile_cx0) as usize;
                let dst_col0 = (sub_cx0 - rect_x0) as usize;

                for cy in sub_cy0..sub_cy1 {
                    let src_row = (cy - tile_cy0) as usize;
                    let src_start = (src_row * tile_side + src_col0) * 4;
                    let dst_start = ((cy - rect_y0) as usize) * stride + dst_col0 * 4;
                    let src_chunks = src_data[src_start..src_start + count * 4]
                        .as_chunks::<4>()
                        .0;
                    let dst_chunks = out_rgba[dst_start..dst_start + count * 4]
                        .as_chunks_mut::<4>()
                        .0;

                    if mode == BlendMode::Normal {
                        if opacity_is_one {
                            for (dst, &src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                                let sa_u8 = src[3];
                                if sa_u8 == 0 {
                                    continue;
                                }
                                if sa_u8 == 255 || dst[3] == 0 {
                                    *dst = src;
                                    continue;
                                }
                                blend_normal_straight_fast(dst, src, f32::from(sa_u8) * INV_255);
                            }
                        } else {
                            let op_scale = opacity * INV_255;
                            for (dst, &src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                                if src[3] == 0 {
                                    continue;
                                }
                                let sa = f32::from(src[3]) * op_scale;
                                if sa <= 1e-5 {
                                    continue;
                                }
                                if dst[3] == 0 {
                                    *dst = [
                                        src[0],
                                        src[1],
                                        src[2],
                                        (sa * 255.0).round().clamp(0.0, 255.0) as u8,
                                    ];
                                    continue;
                                }
                                blend_normal_straight_fast(dst, src, sa);
                            }
                        }
                    } else {
                        let op_scale = opacity * INV_255;
                        for (dst, &src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                            if src[3] == 0 {
                                continue;
                            }
                            let sa = f32::from(src[3]) * op_scale;
                            if sa <= 1e-5 {
                                continue;
                            }
                            blend_mode_straight_fast(dst, src, sa, mode);
                        }
                    }
                }
            }
        }
        return;
    }

    // General path with mask and/or clipping base (still tile-aligned on source + tile-cached on mask/clip)
    let mut mask_reader = mask_opt.map(CachedMaskReader::new);
    let mut clip_reader = clip_base.and_then(CachedClipBaseReader::new);
    if clip_base.is_some() && clip_reader.is_none() {
        return;
    }
    let op_scale = opacity * INV_255;

    for ty in ty0..=ty1 {
        let tile_cy0 = i64::from(ty) * CPU_TILE_SIZE_I64 + off_y;
        let sub_cy0 = iy0.max(tile_cy0);
        let sub_cy1 = iy1.min(tile_cy0 + CPU_TILE_SIZE_I64);
        for tx in tx0..=tx1 {
            let Some(src_tile) = surf.get_tile(TileCoord::new(tx, ty)) else {
                continue;
            };
            let src_data = src_tile.data.as_slice();
            let tile_cx0 = i64::from(tx) * CPU_TILE_SIZE_I64 + off_x;
            let sub_cx0 = ix0.max(tile_cx0);
            let sub_cx1 = ix1.min(tile_cx0 + CPU_TILE_SIZE_I64);
            let count = (sub_cx1 - sub_cx0) as usize;
            let src_col0 = (sub_cx0 - tile_cx0) as usize;
            let dst_col0 = (sub_cx0 - rect_x0) as usize;

            for cy in sub_cy0..sub_cy1 {
                let src_row = (cy - tile_cy0) as usize;
                let src_start = (src_row * tile_side + src_col0) * 4;
                let dst_start = ((cy - rect_y0) as usize) * stride + dst_col0 * 4;
                let src_chunks = src_data[src_start..src_start + count * 4]
                    .as_chunks::<4>()
                    .0;
                let dst_chunks = out_rgba[dst_start..dst_start + count * 4]
                    .as_chunks_mut::<4>()
                    .0;

                for (i, (dst, &src)) in dst_chunks.iter_mut().zip(src_chunks.iter()).enumerate() {
                    if src[3] == 0 {
                        continue;
                    }
                    if let Some(([this_lo, this_hi], [under_lo, under_hi])) = blend_if {
                        let this_luma = ((54u32 * u32::from(src[0])
                            + 183u32 * u32::from(src[1])
                            + 19u32 * u32::from(src[2]))
                            >> 8) as u8;
                        if this_luma < this_lo || this_luma > this_hi {
                            continue;
                        }
                        if dst[3] > 0 {
                            let under_luma = ((54u32 * u32::from(dst[0])
                                + 183u32 * u32::from(dst[1])
                                + 19u32 * u32::from(dst[2]))
                                >> 8) as u8;
                            if under_luma < under_lo || under_luma > under_hi {
                                continue;
                            }
                        }
                    }
                    let cx = sub_cx0 + i as i64;
                    let mask_a = match &mut mask_reader {
                        Some(mr) => mr.get_alpha(cx - mask_off_x, cy - mask_off_y),
                        None => 255,
                    };
                    if mask_a == 0 {
                        continue;
                    }
                    let clip_a = match &mut clip_reader {
                        Some(cr) => cr.get_alpha(cx, cy),
                        None => 255,
                    };
                    if clip_a == 0 {
                        continue;
                    }
                    let sa = (f32::from(src[3]) * op_scale)
                        * (f32::from(mask_a) * INV_255)
                        * (f32::from(clip_a) * INV_255);
                    if sa <= 1e-5 {
                        continue;
                    }
                    if mode == BlendMode::Normal {
                        if dst[3] == 0 {
                            *dst = [
                                src[0],
                                src[1],
                                src[2],
                                (sa * 255.0).round().clamp(0.0, 255.0) as u8,
                            ];
                        } else if sa >= 1.0 - 1e-5 {
                            *dst = [src[0], src[1], src[2], 255];
                        } else {
                            blend_normal_straight_fast(dst, src, sa);
                        }
                    } else {
                        blend_mode_straight_fast(dst, src, sa, mode);
                    }
                }
            }
        }
    }
}

/// Composites a non-destructive `LayerKind::Adjustment` onto `out_rgba` for canvas/LOD rect
/// `[rect_x0..rect_x0+w, rect_y0..rect_y0+h]` (at mip level `lod`: canvas coord = lod_coord << lod).
#[allow(clippy::too_many_arguments)]
pub fn composite_adjustment_layer_onto(
    layer: &Layer,
    spec: &AdjustmentSpec,
    clip_base: Option<&Layer>,
    rect_x0: i64,
    rect_y0: i64,
    w: u32,
    h: u32,
    lod: u8,
    out_rgba: &mut [u8],
) {
    const INV_255: f32 = 1.0 / 255.0;
    let opacity = layer.meta.effective_opacity();
    if !layer.meta.visible || opacity <= 1e-5 {
        return;
    }
    let compiled = CompiledAdjustment::compile(spec);
    let mode = layer.meta.blend_mode;
    let mask_opt = if layer.meta.mask_enabled {
        layer.mask.as_ref()
    } else {
        None
    };
    let mask_off_x = i64::from(layer.meta.mask_offset_x);
    let mask_off_y = i64::from(layer.meta.mask_offset_y);
    let mut mask_reader = mask_opt.map(CachedMaskReader::new);
    let mut clip_reader = clip_base.and_then(CachedClipBaseReader::new);
    let stride = (w as usize) * 4;

    for row in 0..(h as usize) {
        let cy = (rect_y0 + row as i64) << lod;
        let dst_row = &mut out_rgba[row * stride..(row + 1) * stride];
        for col in 0..(w as usize) {
            let off = col * 4;
            let dst_a = dst_row[off + 3];
            if dst_a == 0 {
                continue;
            }
            let cx = (rect_x0 + col as i64) << lod;
            let mut eff = opacity;
            if let Some(ref mut mr) = mask_reader {
                let ma = mr.get_alpha(cx - mask_off_x, cy - mask_off_y);
                if ma == 0 {
                    continue;
                }
                eff *= f32::from(ma) * INV_255;
            }
            if let Some(ref mut cr) = clip_reader {
                let ca = cr.get_alpha(cx, cy);
                if ca == 0 {
                    continue;
                }
                eff *= f32::from(ca) * INV_255;
            }
            if eff <= 1e-5 {
                continue;
            }
            let r = dst_row[off];
            let g = dst_row[off + 1];
            let b = dst_row[off + 2];
            let [ar, ag, ab] = compiled.apply_rgb(r, g, b);
            let adj_rgb = if mode == BlendMode::Normal {
                [ar, ag, ab]
            } else {
                let br = (blend_channel(mode, f32::from(r) * INV_255, f32::from(ar) * INV_255)
                    * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let bg = (blend_channel(mode, f32::from(g) * INV_255, f32::from(ag) * INV_255)
                    * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let bb = (blend_channel(mode, f32::from(b) * INV_255, f32::from(ab) * INV_255)
                    * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                [br, bg, bb]
            };
            if eff >= 1.0 - 1e-5 {
                dst_row[off] = adj_rgb[0];
                dst_row[off + 1] = adj_rgb[1];
                dst_row[off + 2] = adj_rgb[2];
            } else {
                let inv = 1.0 - eff;
                dst_row[off] = (f32::from(r) * inv + f32::from(adj_rgb[0]) * eff)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                dst_row[off + 1] = (f32::from(g) * inv + f32::from(adj_rgb[1]) * eff)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                dst_row[off + 2] = (f32::from(b) * inv + f32::from(adj_rgb[2]) * eff)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Composites `layers` (bottom-to-top) into `out_rgba` for canvas rect `[x0..x0+w, y0..y0+h]`.
/// `out_rgba` must have length `>= w * h * 4`.
pub fn composite_rect_layers(
    layers: &[Layer],
    canvas_bg: Option<[u8; 3]>,
    x0: i32,
    y0: i32,
    w: u32,
    h: u32,
    out_rgba: &mut [u8],
) {
    let expected = (w as usize) * (h as usize) * 4;
    if w == 0 || h == 0 || out_rgba.len() < expected {
        return;
    }

    // Initialize destination buffer
    match canvas_bg {
        Some([r, g, b]) => {
            for px in out_rgba[..expected].as_chunks_mut::<4>().0 {
                *px = [r, g, b, 255];
            }
        }
        None => {
            out_rgba[..expected].fill(0);
        }
    }

    composite_layers_range_onto(layers, 0..layers.len(), x0, y0, w, h, out_rgba);
}

/// Composites `layers[range]` onto an already-initialized `out_rgba` buffer (used by full-stack
/// compositing and 3-tier layer projection caching).
pub fn composite_layers_range_onto(
    layers: &[Layer],
    range: std::ops::Range<usize>,
    x0: i32,
    y0: i32,
    w: u32,
    h: u32,
    out_rgba: &mut [u8],
) {
    let expected = (w as usize) * (h as usize) * 4;
    if w == 0 || h == 0 || out_rgba.len() < expected {
        return;
    }
    let rect_x0 = i64::from(x0);
    let rect_y0 = i64::from(y0);

    for idx in range {
        let Some(layer) = layers.get(idx) else {
            break;
        };
        if !layer.meta.visible || layer.meta.effective_opacity() <= 1e-5 {
            continue;
        }
        // Inherit ancestor Layer Group visibility (hiding a Group hides all descendants).
        let mut ancestor_hidden = false;
        let mut cur_parent = layer.meta.parent_id;
        let mut depth = 0usize;
        while let Some(pid) = cur_parent
            && depth < 16
        {
            depth += 1;
            if let Some(parent) = layers.iter().find(|l| l.meta.id == pid) {
                if !parent.meta.visible || parent.meta.effective_opacity() <= 1e-5 {
                    ancestor_hidden = true;
                    break;
                }
                cur_parent = parent.meta.parent_id;
            } else {
                break;
            }
        }
        if ancestor_hidden {
            continue;
        }
        let clip_base = if layer.meta.clipped_to_below {
            match find_clip_base_index(layers, idx) {
                Some(base_idx) => Some(&layers[base_idx]),
                None => continue,
            }
        } else {
            None
        };
        composite_single_layer_onto(layer, clip_base, rect_x0, rect_y0, w, h, out_rgba);
    }
}
