//! Deterministic CPU reference W3C Compositing & Blending Level 1 (Straight / Unpremultiplied RGBA8).
//!
//! Pure Rust, zero GPU dependency — shared identically by `editor-headless`, golden unit tests,
//! the Milestone 9D incremental tile compositor, and Milestone 9E ORA/flat export.

use editor_protocol::BlendMode;

use crate::document::{Layer, LayerContent};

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
fn find_clip_base_index(layers: &[Layer], idx: usize) -> Option<usize> {
    let mut i = idx;
    while i > 0 {
        i -= 1;
        let cand = &layers[i];
        if !cand.meta.clipped_to_below {
            if cand.meta.visible && cand.meta.opacity > 1e-4 {
                return Some(i);
            }
            return None;
        }
    }
    None
}

/// Samples a layer's effective alpha (`0..=255`) at canvas coordinate `(cx, cy)` including
/// its own opacity and enabled layer mask (used as clipping base alpha).
fn sample_layer_effective_alpha(layer: &Layer, cx: i64, cy: i64) -> u8 {
    let LayerContent::Raster(surf) = &layer.content else {
        return 0;
    };
    let lx = cx - i64::from(layer.meta.offset_x);
    let ly = cy - i64::from(layer.meta.offset_y);
    let src_a = surf.get_pixel(lx, ly)[3];
    if src_a == 0 {
        return 0;
    }
    let mask_a = if layer.meta.mask_enabled {
        layer
            .mask
            .as_ref()
            .map(|m| {
                m.get_alpha(
                    cx - i64::from(layer.meta.mask_offset_x),
                    cy - i64::from(layer.meta.mask_offset_y),
                )
            })
            .unwrap_or(255)
    } else {
        255
    };
    if mask_a == 0 {
        return 0;
    }
    let eff = (f32::from(src_a) / 255.0)
        * layer.meta.opacity.clamp(0.0, 1.0)
        * (f32::from(mask_a) / 255.0);
    (eff * 255.0).round().clamp(0.0, 255.0) as u8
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
                px[0] = r;
                px[1] = g;
                px[2] = b;
                px[3] = 255;
            }
        }
        None => {
            out_rgba[..expected].fill(0);
        }
    }

    let rect_x0 = i64::from(x0);
    let rect_y0 = i64::from(y0);
    let rect_x1 = rect_x0 + i64::from(w);
    let rect_y1 = rect_y0 + i64::from(h);

    for (idx, layer) in layers.iter().enumerate() {
        if !layer.meta.visible || layer.meta.opacity <= 1e-5 {
            continue;
        }
        let LayerContent::Raster(surf) = &layer.content else {
            continue;
        };
        let Some([bx0, by0, bx1, by1]) =
            surf.canvas_bounds_px(layer.meta.offset_x, layer.meta.offset_y)
        else {
            continue;
        };
        let ix0 = rect_x0.max(i64::from(bx0));
        let iy0 = rect_y0.max(i64::from(by0));
        let ix1 = rect_x1.min(i64::from(bx1));
        let iy1 = rect_y1.min(i64::from(by1));
        if ix0 >= ix1 || iy0 >= iy1 {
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

        let opacity = layer.meta.opacity;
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

        for cy in iy0..iy1 {
            let row_off = ((cy - rect_y0) as usize) * stride;
            let ly = cy - off_y;
            for cx in ix0..ix1 {
                let src = surf.get_pixel(cx - off_x, ly);
                if src[3] == 0 {
                    continue;
                }
                let mask_a = match mask_opt {
                    Some(m) => m.get_alpha(cx - mask_off_x, cy - mask_off_y),
                    None => 255,
                };
                if mask_a == 0 {
                    continue;
                }
                let clip_a = match clip_base {
                    Some(base) => sample_layer_effective_alpha(base, cx, cy),
                    None => 255,
                };
                if clip_a == 0 {
                    continue;
                }
                let px_off = row_off + ((cx - rect_x0) as usize) * 4;
                let dst = [
                    out_rgba[px_off],
                    out_rgba[px_off + 1],
                    out_rgba[px_off + 2],
                    out_rgba[px_off + 3],
                ];
                let res = composite_pixel_straight(dst, src, opacity, mask_a, clip_a, mode);
                out_rgba[px_off..px_off + 4].copy_from_slice(&res);
            }
        }
    }
}
