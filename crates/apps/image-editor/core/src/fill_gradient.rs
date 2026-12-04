//! Pure-Rust deterministic Flood Fill (Paint Bucket) and Multi-Stop Gradient engine
//! for sparse `256×256` CoW [`TiledSurface`] and [`TiledMask`].
//!
//! Gradient geometry and dithering follow Photon's legacy Krita-style engine:
//! - 6 shapes: `Linear`, `Bilinear`, `Radial`, `Square`, `Conical`, `Spiral`
//! - 3 repeat modes: `None`, `Forwards`, `Alternating`
//! - Multi-stop premultiplied-alpha-safe color ramp interpolation
//! - 4×4 Bayer ordered dithering, 7 W3C blend modes, `SelectionMask`, `alpha_lock`, and `LayerEditTarget::Mask`.

use std::collections::VecDeque;
use std::f64::consts::TAU;

use editor_protocol::{
    BlendMode, GradientKind, GradientParams, GradientRepeat, GradientStop, LayerEditTarget,
};
use rayon::prelude::*;

use crate::EditorDocument;
use crate::blend;
use crate::history::{HistoryOp, HistoryRecord};
use crate::selection::SelectionReader;
use crate::tile::{CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord, TiledMask, TiledSurface};

const BAYER_4X4: [[f32; 4]; 4] = [
    [0.0 / 16.0 - 0.5, 0.0, 2.0 / 16.0 - 0.5, 10.0 / 16.0 - 0.5],
    [
        12.0 / 16.0 - 0.5,
        4.0 / 16.0 - 0.5,
        14.0 / 16.0 - 0.5,
        6.0 / 16.0 - 0.5,
    ],
    [
        3.0 / 16.0 - 0.5,
        11.0 / 16.0 - 0.5,
        1.0 / 16.0 - 0.5,
        9.0 / 16.0 - 0.5,
    ],
    [
        15.0 / 16.0 - 0.5,
        7.0 / 16.0 - 0.5,
        13.0 / 16.0 - 0.5,
        5.0 / 16.0 - 0.5,
    ],
];

/// Normalizes and sorts gradient stops into `(pos, rgb, alpha)` tuples.
pub fn normalize_gradient_ramp(stops: &[GradientStop]) -> Vec<(f32, [u8; 3], f32)> {
    let mut ramp: Vec<(f32, [u8; 3], f32)> = if stops.len() >= 2 {
        stops
            .iter()
            .map(|s| {
                (
                    s.pos.clamp(0.0, 1.0) as f32,
                    s.color,
                    s.alpha.clamp(0.0, 1.0) as f32,
                )
            })
            .collect()
    } else if let Some(s) = stops.first() {
        let p = (0.0, s.color, s.alpha.clamp(0.0, 1.0) as f32);
        vec![p, (1.0, s.color, p.2)]
    } else {
        vec![(0.0, [0, 0, 0], 1.0), (1.0, [255, 255, 255], 1.0)]
    };
    ramp.sort_by(|a, b| a.0.total_cmp(&b.0));
    ramp
}

/// Evaluates a normalized gradient ramp at `t_in` in `[0.0, 1.0]` with premultiplied-alpha-safe lerp.
#[inline]
pub fn sample_gradient_ramp(
    ramp: &[(f32, [u8; 3], f32)],
    t_in: f32,
    reverse: bool,
) -> ([f32; 3], f32) {
    let t = if reverse { 1.0 - t_in } else { t_in }.clamp(0.0, 1.0);
    if ramp.is_empty() {
        return ([0.0, 0.0, 0.0], 0.0);
    }
    if t <= ramp[0].0 {
        let c = ramp[0].1;
        return (
            [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])],
            ramp[0].2,
        );
    }
    let last = ramp.len() - 1;
    if t >= ramp[last].0 {
        let c = ramp[last].1;
        return (
            [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])],
            ramp[last].2,
        );
    }
    for i in 0..last {
        let (p0, c0, a0) = ramp[i];
        let (p1, c1, a1) = ramp[i + 1];
        if t >= p0 && t <= p1 {
            let span = (p1 - p0).max(1e-6);
            let f = ((t - p0) / span).clamp(0.0, 1.0);
            let inv = 1.0 - f;
            let a = a0 * inv + a1 * f;
            let denom = a.max(1e-5);
            let r = (f32::from(c0[0]) * a0 * inv + f32::from(c1[0]) * a1 * f) / denom;
            let g = (f32::from(c0[1]) * a0 * inv + f32::from(c1[1]) * a1 * f) / denom;
            let b = (f32::from(c0[2]) * a0 * inv + f32::from(c1[2]) * a1 * f) / denom;
            return ([r, g, b], a);
        }
    }
    let c = ramp[last].1;
    (
        [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])],
        ramp[last].2,
    )
}

/// Evaluates the gradient RGBA at canvas pixel `(px, py)` (shared by Core commit and GUI preview).
#[inline]
pub fn evaluate_gradient_pixel(
    px: i32,
    py: i32,
    params: &GradientParams,
    ramp: &[(f32, [u8; 3], f32)],
) -> [u8; 4] {
    let dx = params.end[0] - params.start[0];
    let dy = params.end[1] - params.start[1];
    let len_sq = dx * dx + dy * dy;
    let len = len_sq.sqrt();
    if len < 1e-6 {
        return [0, 0, 0, 0];
    }
    let vx = f64::from(px) + 0.5 - params.start[0];
    let vy = f64::from(py) + 0.5 - params.start[1];

    let raw_t = match params.kind {
        GradientKind::Linear => (vx * dx + vy * dy) / len_sq,
        GradientKind::Bilinear => ((vx * dx + vy * dy) / len_sq).abs(),
        GradientKind::Radial => vx.hypot(vy) / len,
        GradientKind::Square => {
            let ux = dx / len;
            let uy = dy / len;
            let rx = (vx * ux + vy * uy).abs();
            let ry = (-vx * uy + vy * ux).abs();
            rx.max(ry) / len
        }
        GradientKind::Conical => {
            let base_angle = dy.atan2(dx);
            (vy.atan2(vx) - base_angle).rem_euclid(TAU) / TAU
        }
        GradientKind::Spiral => {
            let base_angle = dy.atan2(dx);
            let dist = vx.hypot(vy) / len;
            let a = (vy.atan2(vx) - base_angle).rem_euclid(TAU) / TAU;
            (dist + a).rem_euclid(1.0)
        }
    };

    let t = match params.repeat {
        GradientRepeat::None => raw_t.clamp(0.0, 1.0),
        GradientRepeat::Forwards => raw_t.rem_euclid(1.0),
        GradientRepeat::Alternating => {
            let m = raw_t.rem_euclid(2.0);
            if m <= 1.0 { m } else { 2.0 - m }
        }
    } as f32;

    let ([rf, gf, bf], ramp_a) = sample_gradient_ramp(ramp, t, params.reverse);
    let a = (ramp_a * params.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    if a <= 1e-5 {
        return [0, 0, 0, 0];
    }
    let d = if params.dither {
        BAYER_4X4[(py.rem_euclid(4)) as usize][(px.rem_euclid(4)) as usize]
    } else {
        0.0
    };
    [
        (rf + d).round().clamp(0.0, 255.0) as u8,
        (gf + d).round().clamp(0.0, 255.0) as u8,
        (bf + d).round().clamp(0.0, 255.0) as u8,
        (a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

#[inline]
fn color_within_tolerance(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
    let t = i32::from(tol);
    (i32::from(a[0]) - i32::from(b[0])).abs() <= t
        && (i32::from(a[1]) - i32::from(b[1])).abs() <= t
        && (i32::from(a[2]) - i32::from(b[2])).abs() <= t
        && (i32::from(a[3]) - i32::from(b[3])).abs() <= t
}

#[inline]
fn rgba_luma(c: [u8; 4]) -> u8 {
    ((f32::from(c[0]) * 0.299 + f32::from(c[1]) * 0.587 + f32::from(c[2]) * 0.114)
        .round()
        .clamp(0.0, 255.0)) as u8
}

/// Applies deterministic Flood Fill (`PaintBucket`) onto the active raster layer or layer mask.
#[allow(clippy::too_many_arguments)]
pub fn flood_fill_doc(
    doc: &mut EditorDocument,
    x: i32,
    y: i32,
    rgba: [u8; 4],
    opacity: f32,
    tolerance: u8,
    contiguous: bool,
    sample_all_layers: bool,
    blend_mode: BlendMode,
) -> Result<(), (&'static str, String)> {
    let w = doc.canvas_width as i32;
    let h = doc.canvas_height as i32;
    if w <= 0 || h <= 0 || x < 0 || y < 0 || x >= w || y >= h {
        return Err((
            "out_of_bounds",
            "flood fill seed is outside canvas".to_owned(),
        ));
    }
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.0 || rgba[3] == 0 {
        return Ok(());
    }
    let Some(aid) = doc.active_layer_id else {
        return Err(("no_active_layer", "no active layer".to_owned()));
    };
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == aid) else {
        return Err(("layer_not_found", "active layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot fill a locked layer".to_owned()));
    }

    let sel_opt = doc.selection().cloned();
    if let Some(sel) = &sel_opt
        && sel.alpha_at(x, y) == 0
    {
        return Ok(());
    }
    let [bx0, by0, bx1, by1] = sel_opt
        .as_ref()
        .and_then(|s| s.bounds_px())
        .map(|[sx0, sy0, sx1, sy1]| [sx0.max(0), sy0.max(0), sx1.min(w), sy1.min(h)])
        .unwrap_or([0, 0, w, h]);
    if bx1 <= bx0 || by1 <= by0 {
        return Ok(());
    }
    let rw = (bx1 - bx0) as usize;
    let rh = (by1 - by0) as usize;

    // Mask edit target
    if doc.active_edit_target == LayerEditTarget::Mask {
        let Some(mask) = doc.layers[pos].mask.clone() else {
            return Err(("no_mask", "active layer has no mask".to_owned()));
        };
        let mox = doc.layers[pos].meta.mask_offset_x;
        let moy = doc.layers[pos].meta.mask_offset_y;
        let seed_v = mask.get_alpha(i64::from(x - mox), i64::from(y - moy));
        let fill_v = rgba_luma(rgba);
        let mut new_mask = mask.clone();
        let mut sel_reader = sel_opt.as_ref().map(SelectionReader::new);

        let apply_mask_px = |m: &mut TiledMask, px: i32, py: i32, sel_a: u8| {
            let eff_a =
                (op * (f32::from(rgba[3]) / 255.0) * (f32::from(sel_a) / 255.0)).clamp(0.0, 1.0);
            if eff_a <= 0.0 {
                return;
            }
            let lx = i64::from(px - mox);
            let ly = i64::from(py - moy);
            let old_v = m.get_alpha(lx, ly);
            let out_v = (f32::from(old_v) * (1.0 - eff_a) + f32::from(fill_v) * eff_a)
                .round()
                .clamp(0.0, 255.0) as u8;
            m.set_alpha(lx, ly, out_v);
        };

        if !contiguous {
            for py in by0..by1 {
                for px in bx0..bx1 {
                    let sa = sel_reader.as_mut().map(|r| r.get(px, py)).unwrap_or(255);
                    if sa == 0 {
                        continue;
                    }
                    let v = mask.get_alpha(i64::from(px - mox), i64::from(py - moy));
                    if (i32::from(v) - i32::from(seed_v)).abs() <= i32::from(tolerance) {
                        apply_mask_px(&mut new_mask, px, py, sa);
                    }
                }
            }
        } else {
            let mut visited = vec![false; rw * rh];
            let mut q = VecDeque::with_capacity(512);
            let sx = (x - bx0) as usize;
            let sy = (y - by0) as usize;
            visited[sy * rw + sx] = true;
            q.push_back((x, y));
            while let Some((cx, cy)) = q.pop_front() {
                let sa = sel_reader.as_mut().map(|r| r.get(cx, cy)).unwrap_or(255);
                apply_mask_px(&mut new_mask, cx, cy, sa);
                for (nx, ny) in [(cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)] {
                    if nx < bx0 || nx >= bx1 || ny < by0 || ny >= by1 {
                        continue;
                    }
                    let idx = ((ny - by0) as usize) * rw + ((nx - bx0) as usize);
                    if visited[idx] {
                        continue;
                    }
                    let nsa = sel_reader.as_mut().map(|r| r.get(nx, ny)).unwrap_or(255);
                    if nsa == 0 {
                        continue;
                    }
                    let v = mask.get_alpha(i64::from(nx - mox), i64::from(ny - moy));
                    if (i32::from(v) - i32::from(seed_v)).abs() <= i32::from(tolerance) {
                        visited[idx] = true;
                        q.push_back((nx, ny));
                    }
                }
            }
        }

        let op_hist = HistoryOp::ReplaceLayerMask {
            layer_id: aid,
            old_mask: Some(mask),
            new_mask: Some(new_mask),
            old_offset_x: mox,
            old_offset_y: moy,
            new_offset_x: mox,
            new_offset_y: moy,
        };
        doc.apply_history_op(&op_hist, true);
        doc.push_history(HistoryRecord::new("Flood Fill Mask", op_hist, None));
        return Ok(());
    }

    // Pixels edit target
    let Some(src_surf) = doc.layers[pos].raster_surface().cloned() else {
        return Err((
            "not_raster_layer",
            "active layer is not a raster layer (rasterize first)".to_owned(),
        ));
    };
    let off_x = doc.layers[pos].meta.offset_x;
    let off_y = doc.layers[pos].meta.offset_y;
    let alpha_lock = doc.layers[pos].meta.alpha_lock;

    // Pre-composite active region once when `sample_all_layers == true` (O(1) per-pixel lookup)
    let comp_buf: Option<Vec<u8>> = if sample_all_layers {
        let mut buf = vec![0u8; rw * rh * 4];
        doc.composite_rect(bx0, by0, rw as u32, rh as u32, &mut buf);
        Some(buf)
    } else {
        None
    };

    let sample_src = |px: i32, py: i32| -> [u8; 4] {
        if let Some(buf) = &comp_buf {
            let off = (((py - by0) as usize) * rw + ((px - bx0) as usize)) * 4;
            [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
        } else {
            src_surf.get_pixel(i64::from(px - off_x), i64::from(py - off_y))
        }
    };

    let seed = sample_src(x, y);
    let mut new_surf = src_surf.clone();
    let mut sel_reader = sel_opt.as_ref().map(SelectionReader::new);

    let apply_px = |surf: &mut TiledSurface, px: i32, py: i32, sel_a: u8| {
        let lx = i64::from(px - off_x);
        let ly = i64::from(py - off_y);
        let dst = surf.get_pixel(lx, ly);
        if alpha_lock && dst[3] == 0 {
            return;
        }
        let mut out = blend::composite_pixel_straight(dst, rgba, op, sel_a, 255, blend_mode);
        if alpha_lock {
            out[3] = dst[3];
        }
        surf.set_pixel(lx, ly, out);
    };

    if !contiguous {
        for py in by0..by1 {
            for px in bx0..bx1 {
                let sa = sel_reader.as_mut().map(|r| r.get(px, py)).unwrap_or(255);
                if sa == 0 {
                    continue;
                }
                if color_within_tolerance(sample_src(px, py), seed, tolerance) {
                    apply_px(&mut new_surf, px, py, sa);
                }
            }
        }
    } else {
        let mut visited = vec![false; rw * rh];
        let mut q = VecDeque::with_capacity(512);
        let sx = (x - bx0) as usize;
        let sy = (y - by0) as usize;
        visited[sy * rw + sx] = true;
        q.push_back((x, y));
        while let Some((cx, cy)) = q.pop_front() {
            let sa = sel_reader.as_mut().map(|r| r.get(cx, cy)).unwrap_or(255);
            apply_px(&mut new_surf, cx, cy, sa);
            for (nx, ny) in [(cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)] {
                if nx < bx0 || nx >= bx1 || ny < by0 || ny >= by1 {
                    continue;
                }
                let idx = ((ny - by0) as usize) * rw + ((nx - bx0) as usize);
                if visited[idx] {
                    continue;
                }
                let nsa = sel_reader.as_mut().map(|r| r.get(nx, ny)).unwrap_or(255);
                if nsa == 0 {
                    continue;
                }
                if color_within_tolerance(sample_src(nx, ny), seed, tolerance) {
                    visited[idx] = true;
                    q.push_back((nx, ny));
                }
            }
        }
    }

    doc.floating_move = None;
    let op_hist = HistoryOp::ReplaceLayerSurface {
        layer_id: aid,
        old_surface: src_surf,
        old_offset_x: off_x,
        old_offset_y: off_y,
        new_surface: new_surf,
        new_offset_x: off_x,
        new_offset_y: off_y,
    };
    doc.apply_history_op(&op_hist, true);
    doc.push_history(HistoryRecord::new("Flood Fill", op_hist, None));
    Ok(())
}

/// Renders a deterministic multi-stop gradient onto the active raster layer or layer mask.
pub fn draw_gradient_doc(
    doc: &mut EditorDocument,
    params: &GradientParams,
) -> Result<(), (&'static str, String)> {
    let dx = params.end[0] - params.start[0];
    let dy = params.end[1] - params.start[1];
    if dx.hypot(dy) < 1e-4 {
        return Ok(());
    }
    let w = doc.canvas_width as i32;
    let h = doc.canvas_height as i32;
    if w <= 0 || h <= 0 || params.opacity <= 0.0 {
        return Ok(());
    }
    let Some(aid) = doc.active_layer_id else {
        return Err(("no_active_layer", "no active layer".to_owned()));
    };
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == aid) else {
        return Err(("layer_not_found", "active layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err((
            "layer_locked",
            "cannot draw gradient on a locked layer".to_owned(),
        ));
    }

    let sel_opt = doc.selection().cloned();
    let [bx0, by0, bx1, by1] = sel_opt
        .as_ref()
        .and_then(|s| s.bounds_px())
        .map(|[sx0, sy0, sx1, sy1]| [sx0.max(0), sy0.max(0), sx1.min(w), sy1.min(h)])
        .unwrap_or([0, 0, w, h]);
    if bx1 <= bx0 || by1 <= by0 {
        return Ok(());
    }

    let ramp = normalize_gradient_ramp(&params.stops);

    // Mask edit target
    if doc.active_edit_target == LayerEditTarget::Mask {
        let Some(mask) = doc.layers[pos].mask.clone() else {
            return Err(("no_mask", "active layer has no mask".to_owned()));
        };
        let mox = doc.layers[pos].meta.mask_offset_x;
        let moy = doc.layers[pos].meta.mask_offset_y;
        let mut new_mask = mask.clone();
        let mut sel_reader = sel_opt.as_ref().map(SelectionReader::new);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let sa = sel_reader.as_mut().map(|r| r.get(px, py)).unwrap_or(255);
                if sa == 0 {
                    continue;
                }
                let g = evaluate_gradient_pixel(px, py, params, &ramp);
                if g[3] == 0 {
                    continue;
                }
                let eff_a = (f32::from(g[3]) / 255.0) * (f32::from(sa) / 255.0);
                let luma = rgba_luma(g);
                let lx = i64::from(px - mox);
                let ly = i64::from(py - moy);
                let old_v = new_mask.get_alpha(lx, ly);
                let out_v = (f32::from(old_v) * (1.0 - eff_a) + f32::from(luma) * eff_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                new_mask.set_alpha(lx, ly, out_v);
            }
        }
        let op_hist = HistoryOp::ReplaceLayerMask {
            layer_id: aid,
            old_mask: Some(mask),
            new_mask: Some(new_mask),
            old_offset_x: mox,
            old_offset_y: moy,
            new_offset_x: mox,
            new_offset_y: moy,
        };
        doc.apply_history_op(&op_hist, true);
        doc.push_history(HistoryRecord::new("Gradient Mask", op_hist, None));
        return Ok(());
    }

    // Pixels edit target (parallel per-tile via rayon)
    let Some(src_surf) = doc.layers[pos].raster_surface().cloned() else {
        return Err((
            "not_raster_layer",
            "active layer is not a raster layer (rasterize first)".to_owned(),
        ));
    };
    let off_x = doc.layers[pos].meta.offset_x;
    let off_y = doc.layers[pos].meta.offset_y;
    let alpha_lock = doc.layers[pos].meta.alpha_lock;

    let tile_sz = CPU_TILE_SIZE as i32;
    let tx0 = (bx0 - off_x).div_euclid(tile_sz);
    let ty0 = (by0 - off_y).div_euclid(tile_sz);
    let tx1 = (bx1 - 1 - off_x).div_euclid(tile_sz);
    let ty1 = (by1 - 1 - off_y).div_euclid(tile_sz);

    let mut coords = Vec::with_capacity(((tx1 - tx0 + 1) * (ty1 - ty0 + 1)) as usize);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            coords.push(TileCoord::new(tx, ty));
        }
    }

    let updated: Vec<(TileCoord, Option<Vec<u8>>)> = coords
        .par_iter()
        .map(|&coord| {
            let base_lx = (i64::from(coord.tx) * CPU_TILE_SIZE_I64) as i32;
            let base_ly = (i64::from(coord.ty) * CPU_TILE_SIZE_I64) as i32;
            let base_cx = base_lx + off_x;
            let base_cy = base_ly + off_y;

            let mut buf = src_surf
                .tiles()
                .get(&coord)
                .map(|e| e.data.to_vec())
                .unwrap_or_else(|| vec![0u8; crate::tile::CPU_TILE_RGBA_BYTES]);

            let y_start = by0.max(base_cy);
            let y_end = by1.min(base_cy + tile_sz);
            let x_start = bx0.max(base_cx);
            let x_end = bx1.min(base_cx + tile_sz);
            let mut sel_reader = sel_opt.as_ref().map(SelectionReader::new);
            let mut any_nonzero = false;

            for py in y_start..y_end {
                let ly = (py - base_cy) as usize;
                let row = ly * (CPU_TILE_SIZE as usize);
                for px in x_start..x_end {
                    let sa = sel_reader.as_mut().map(|r| r.get(px, py)).unwrap_or(255);
                    if sa == 0 {
                        continue;
                    }
                    let lx = (px - base_cx) as usize;
                    let off = (row + lx) * 4;
                    let dst = [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]];
                    if alpha_lock && dst[3] == 0 {
                        continue;
                    }
                    let g = evaluate_gradient_pixel(px, py, params, &ramp);
                    if g[3] == 0 {
                        continue;
                    }
                    let mut out =
                        blend::composite_pixel_straight(dst, g, 1.0, sa, 255, params.blend_mode);
                    if alpha_lock {
                        out[3] = dst[3];
                    }
                    buf[off..off + 4].copy_from_slice(&out);
                }
            }
            for chunk in buf.as_chunks::<4>().0 {
                if chunk[3] != 0 {
                    any_nonzero = true;
                    break;
                }
            }
            (coord, if any_nonzero { Some(buf) } else { None })
        })
        .collect();

    let mut new_surf = src_surf.clone();
    let mut touched = Vec::with_capacity(updated.len());
    for (coord, maybe_buf) in updated {
        touched.push(coord);
        if let Some(buf) = maybe_buf {
            *new_surf.get_or_create_tile_mut(coord) = buf;
        }
    }
    new_surf.trim_transparent_tiles(touched);

    doc.floating_move = None;
    let op_hist = HistoryOp::ReplaceLayerSurface {
        layer_id: aid,
        old_surface: src_surf,
        old_offset_x: off_x,
        old_offset_y: off_y,
        new_surface: new_surf,
        new_offset_x: off_x,
        new_offset_y: off_y,
    };
    doc.apply_history_op(&op_hist, true);
    doc.push_history(HistoryRecord::new("Gradient", op_hist, None));
    Ok(())
}
