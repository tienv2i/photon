//! Pure-Rust deterministic Liquify warp engine ported from Photon legacy (`liquify.rs`)
//! onto sparse `256×256` CoW [`TiledSurface`].
//!
//! Modes: `Push`, `Bloat`, `Pucker`, `TwirlCw`, `TwirlCcw`, `Reconstruct`.
//! Smooth `(1 - d²/r²)² * strength` falloff, premultiplied-alpha-safe bilinear sampling,
//! `SelectionMask` attenuation, `alpha_lock`, and gesture-coalesced Undo/Redo.

use editor_protocol::{LiquifyMode, LiquifyStrokeParams};

use crate::EditorDocument;
use crate::history::{HistoryOp, HistoryRecord};
use crate::selection::SelectionReader;
use crate::tile::TiledSurface;

/// Premultiplied-alpha-safe bilinear sampler on `TiledSurface` at layer-local `(lx, ly)`.
#[inline]
fn sample_surface_bilinear(surf: &TiledSurface, lx: f64, ly: f64) -> [u8; 4] {
    let x0 = lx.floor() as i64;
    let y0 = ly.floor() as i64;
    let fx = lx - x0 as f64;
    let fy = ly - y0 as f64;
    let p00 = surf.get_pixel(x0, y0);
    let p10 = surf.get_pixel(x0 + 1, y0);
    let p01 = surf.get_pixel(x0, y0 + 1);
    let p11 = surf.get_pixel(x0 + 1, y0 + 1);
    if (p00[3] | p10[3] | p01[3] | p11[3]) == 0 {
        return [0, 0, 0, 0];
    }
    let weights = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    let samples = [p00, p10, p01, p11];
    let (mut pr, mut pg, mut pb, mut pa) = (0.0, 0.0, 0.0, 0.0);
    for (p, w) in samples.iter().zip(weights.iter()) {
        let a = f64::from(p[3]) / 255.0;
        let wa = w * a;
        pr += f64::from(p[0]) * wa;
        pg += f64::from(p[1]) * wa;
        pb += f64::from(p[2]) * wa;
        pa += wa;
    }
    if pa <= 1e-6 {
        return [0, 0, 0, 0];
    }
    let inv_a = 1.0 / pa;
    [
        (pr * inv_a).round().clamp(0.0, 255.0) as u8,
        (pg * inv_a).round().clamp(0.0, 255.0) as u8,
        (pb * inv_a).round().clamp(0.0, 255.0) as u8,
        (pa * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Applies a Liquify warp stroke onto the active raster layer.
pub fn liquify_stroke_doc(
    doc: &mut EditorDocument,
    points: &[[f64; 2]],
    params: LiquifyStrokeParams,
    gesture_id: Option<String>,
) -> Result<(), (&'static str, String)> {
    if points.is_empty() {
        return Ok(());
    }
    let Some(aid) = doc.active_layer_id else {
        return Err(("no_active_layer", "no active layer".to_owned()));
    };
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == aid) else {
        return Err(("layer_not_found", "active layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot liquify a locked layer".to_owned()));
    }
    let Some(src_surf) = doc.layers[pos].raster_surface().cloned() else {
        return Err((
            "not_raster_layer",
            "liquify requires a raster layer (rasterize first)".to_owned(),
        ));
    };

    let off_x = doc.layers[pos].meta.offset_x;
    let off_y = doc.layers[pos].meta.offset_y;
    let alpha_lock = doc.layers[pos].meta.alpha_lock;
    let doc_w = doc.canvas_width as i32;
    let doc_h = doc.canvas_height as i32;
    if doc_w <= 0 || doc_h <= 0 {
        return Ok(());
    }

    // Record pre-liquify baseline per layer (0-byte CoW Arc clone) so Reconstruct can restore it.
    let baseline = doc
        .liquify_baselines
        .entry(aid)
        .or_insert_with(|| src_surf.clone())
        .clone();

    let sel_opt = doc.selection().cloned();
    let radius = params.radius_px.clamp(4.0, 400.0);
    let strength = params.strength.clamp(0.05, 1.0);
    let r2 = radius * radius;
    let step_dist = (radius * 0.22).max(2.0);
    let mode = params.mode;

    let mut result = src_surf.clone();

    let apply_dab = |surf: &mut TiledSurface, cx: f32, cy: f32, dx: f32, dy: f32| {
        let x_min = ((cx - radius).floor() as i32).max(0);
        let y_min = ((cy - radius).floor() as i32).max(0);
        let x_max = ((cx + radius).ceil() as i32).min(doc_w - 1);
        let y_max = ((cy + radius).ceil() as i32).min(doc_h - 1);
        if x_min > x_max || y_min > y_max {
            return;
        }
        let bw = (x_max - x_min + 1) as usize;
        let bh = (y_max - y_min + 1) as usize;
        let mut patch = vec![[0u8; 4]; bw * bh];
        let mut sel_reader = sel_opt.as_ref().map(SelectionReader::new);

        for py in y_min..=y_max {
            for px in x_min..=x_max {
                let lx = i64::from(px - off_x);
                let ly = i64::from(py - off_y);
                let cur = surf.get_pixel(lx, ly);
                let idx = ((py - y_min) as usize) * bw + ((px - x_min) as usize);
                let sa = sel_reader.as_mut().map(|r| r.get(px, py)).unwrap_or(255);
                if sa == 0 || (alpha_lock && cur[3] == 0) {
                    patch[idx] = cur;
                    continue;
                }
                let rx = px as f32 - cx;
                let ry = py as f32 - cy;
                let d2 = rx * rx + ry * ry;
                if d2 >= r2 {
                    patch[idx] = cur;
                    continue;
                }
                let t = 1.0 - d2 / r2;
                let sel_w = f32::from(sa) / 255.0;
                let falloff = t * t * strength * sel_w;
                if mode == LiquifyMode::Reconstruct {
                    let b = baseline.get_pixel(lx, ly);
                    let inv = 1.0 - falloff;
                    let mix = |a: u8, z: u8| -> u8 {
                        (f32::from(a) * inv + f32::from(z) * falloff)
                            .round()
                            .clamp(0.0, 255.0) as u8
                    };
                    let mut out = [
                        mix(cur[0], b[0]),
                        mix(cur[1], b[1]),
                        mix(cur[2], b[2]),
                        mix(cur[3], b[3]),
                    ];
                    if alpha_lock {
                        out[3] = cur[3];
                    }
                    patch[idx] = out;
                    continue;
                }
                let (sx, sy) = match mode {
                    LiquifyMode::Push => (px as f32 - dx * falloff, py as f32 - dy * falloff),
                    LiquifyMode::Bloat => {
                        let scale = 1.0 - 0.35 * falloff;
                        (cx + rx * scale, cy + ry * scale)
                    }
                    LiquifyMode::Pucker => {
                        let scale = 1.0 + 0.35 * falloff;
                        (cx + rx * scale, cy + ry * scale)
                    }
                    LiquifyMode::TwirlCw => {
                        let angle = -0.45 * falloff;
                        let (sa_r, ca_r) = angle.sin_cos();
                        (cx + rx * ca_r - ry * sa_r, cy + rx * sa_r + ry * ca_r)
                    }
                    LiquifyMode::TwirlCcw => {
                        let angle = 0.45 * falloff;
                        let (sa_r, ca_r) = angle.sin_cos();
                        (cx + rx * ca_r - ry * sa_r, cy + rx * sa_r + ry * ca_r)
                    }
                    LiquifyMode::Reconstruct => unreachable!(),
                };
                let mut sampled = sample_surface_bilinear(
                    surf,
                    f64::from(sx) - f64::from(off_x),
                    f64::from(sy) - f64::from(off_y),
                );
                if alpha_lock {
                    sampled[3] = cur[3];
                }
                patch[idx] = sampled;
            }
        }
        for py in y_min..=y_max {
            for px in x_min..=x_max {
                let idx = ((py - y_min) as usize) * bw + ((px - x_min) as usize);
                surf.set_pixel(i64::from(px - off_x), i64::from(py - off_y), patch[idx]);
            }
        }
    };

    if points.len() == 1 {
        let p = points[0];
        if mode != LiquifyMode::Push {
            apply_dab(&mut result, p[0] as f32, p[1] as f32, 0.0, 0.0);
        }
    } else {
        for seg in points.windows(2) {
            let p0 = seg[0];
            let p1 = seg[1];
            let x0 = p0[0] as f32;
            let y0 = p0[1] as f32;
            let x1 = p1[0] as f32;
            let y1 = p1[1] as f32;
            let vx = x1 - x0;
            let vy = y1 - y0;
            let dist = vx.hypot(vy);
            if dist < 0.25 {
                if mode != LiquifyMode::Push {
                    apply_dab(&mut result, x1, y1, 0.0, 0.0);
                }
                continue;
            }
            let steps = ((dist / step_dist).ceil() as usize).max(1);
            let ddx = vx / steps as f32;
            let ddy = vy / steps as f32;
            for s in 1..=steps {
                let frac = s as f32 / steps as f32;
                apply_dab(&mut result, x0 + vx * frac, y0 + vy * frac, ddx, ddy);
            }
        }
    }

    doc.floating_move = None;
    let op_hist = HistoryOp::ReplaceLayerSurface {
        layer_id: aid,
        old_surface: src_surf,
        old_offset_x: off_x,
        old_offset_y: off_y,
        new_surface: result,
        new_offset_x: off_x,
        new_offset_y: off_y,
    };
    doc.apply_history_op(&op_hist, true);
    doc.push_history(HistoryRecord::new(
        format!("Liquify ({})", mode.label()),
        op_hist,
        gesture_id,
    ));
    Ok(())
}
