//! Photoshop/Krita-grade Single-Source Live Rasterization Brush & Eraser engine,
//! plus composite/layer Eyedropper color sampling.
//!
//! Architecture & invariants:
//! - Pure Rust, `0%` GUI dependency, deterministic across live GUI painting and headless replay.
//! - Precomputed 257-entry 1D falloff LUT (`[u8; 257]`) indexed by `r_sq_norm = (dx² + dy²) / r²`:
//!   **ZERO `sqrt()` or `powf()` calls** in the inner pixel loop.
//! - 3-way exact clipping (`dab_bbox ∩ canvas_bounds ∩ selection_bounds`): zero bleed outside
//!   canvas or active selection, zero tiles allocated when clipped away.
//! - Blotch-free Opacity/Flow: per-stroke sparse `TiledMask` (`stroke_alpha`) accumulates flow
//!   alpha in `[0..=255]`, and each touched pixel is recomputed from its immutable `before` tile
//!   snapshot (`before_rgba` / `before_mask`) — guaranteeing smooth strokes at any Opacity/Flow
//!   with zero color jump on release.
//! - `begin_live_stroke` + `append_live_stroke_points` + `commit_live_stroke` is **bit-for-bit
//!   identical** to `EditorCommand::ApplyBrushStroke`.

use std::collections::HashMap;

use editor_protocol::{BrushKind, BrushStrokeParams, DocumentId, LayerEditTarget, LayerId};

use crate::blend::blend_normal_straight_fast;
use crate::document::{EditorDocument, SharedDocumentStore};
use crate::history::{HistoryOp, HistoryRecord};
use crate::selection::{SelectionMask, SelectionReader};
use crate::tile::{
    CPU_TILE_SIZE, CPU_TILE_SIZE_I64, MaskTileEntry, TileCoord, TileEntry, TiledMask, TiledSurface,
    pixel_to_tile,
};

const INV_255: f32 = 1.0 / 255.0;
const TSU: usize = CPU_TILE_SIZE as usize;

/// Resolved target for an active or atomic brush stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeTarget {
    QuickMask,
    LayerMask { layer_id: LayerId },
    LayerPixels { layer_id: LayerId },
}

/// Active in-progress live stroke session held on [`EditorDocument`].
#[derive(Debug, Clone)]
pub struct ActiveStrokeSession {
    pub(crate) target: StrokeTarget,
    pub(crate) params: BrushStrokeParams,
    pub(crate) lut: [u8; 257],
    pub(crate) last_pos: [f32; 2],
    pub(crate) carry_dist: f32,
    pub(crate) recorded_points: Vec<[f32; 2]>,
    pub(crate) dirty_union: Option<[i32; 4]>,
    pub(crate) stroke_alpha: TiledMask,
    pub(crate) before_rgba: HashMap<TileCoord, Option<TileEntry>>,
    pub(crate) before_mask: HashMap<TileCoord, Option<MaskTileEntry>>,
    pub(crate) before_selection: Option<SelectionMask>,
    pub(crate) quick_mask_live: Option<TiledMask>,
}

fn sanitize_params(mut p: BrushStrokeParams) -> BrushStrokeParams {
    p.size_px = if p.size_px.is_finite() {
        p.size_px.clamp(1.0, 2000.0)
    } else {
        24.0
    };
    p.hardness = if p.hardness.is_finite() {
        p.hardness.clamp(0.0, 1.0)
    } else {
        0.8
    };
    p.opacity = if p.opacity.is_finite() {
        p.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    p.flow = if p.flow.is_finite() {
        p.flow.clamp(0.0, 1.0)
    } else {
        1.0
    };
    p.spacing = if p.spacing.is_finite() {
        p.spacing.clamp(0.01, 5.0)
    } else {
        0.15
    };
    p
}

/// Precomputes a 257-entry 1D falloff LUT indexed by `round((dx² + dy²) / r² * 256)`.
pub fn build_falloff_lut(size_px: f32, hardness: f32) -> [u8; 257] {
    let r = (size_px * 0.5).max(0.5);
    let h = hardness.clamp(0.0, 1.0);
    let mut lut = [0u8; 257];
    for (i, slot) in lut.iter_mut().enumerate() {
        let d = (i as f32 / 256.0).sqrt();
        let alpha = if h >= 0.999 {
            if r <= 1.0 {
                if d < 1.0 { 1.0 } else { 0.0 }
            } else {
                ((1.0 - d) * r).clamp(0.0, 1.0)
            }
        } else if d <= h {
            1.0
        } else if d >= 1.0 {
            0.0
        } else {
            let u = (d - h) / (1.0 - h);
            0.5 * (1.0 + (std::f32::consts::PI * u).cos())
        };
        *slot = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    lut[256] = 0;
    lut
}

#[inline]
fn rgba_to_luma(rgba: [u8; 4]) -> u8 {
    (0.2126 * f32::from(rgba[0]) + 0.7152 * f32::from(rgba[1]) + 0.0722 * f32::from(rgba[2]))
        .round()
        .clamp(0.0, 255.0) as u8
}

#[inline]
fn rect_isect(a: [i32; 4], b: [i32; 4]) -> Option<[i32; 4]> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

#[inline]
fn union_rect(a: Option<[i32; 4]>, b: [i32; 4]) -> Option<[i32; 4]> {
    Some(match a {
        Some(a) => [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ],
        None => b,
    })
}

fn resolve_stroke_target(
    doc: &EditorDocument,
    quick_mask_mode: bool,
) -> Result<StrokeTarget, (&'static str, String)> {
    if quick_mask_mode {
        return Ok(StrokeTarget::QuickMask);
    }
    let layer_id = doc
        .active_layer_id
        .ok_or(("no_active_layer", "no active layer selected".to_owned()))?;
    let layer = doc
        .layers
        .iter()
        .find(|l| l.meta.id == layer_id)
        .ok_or(("layer_not_found", "active layer not found".to_owned()))?;
    if layer.meta.locked {
        return Err((
            "layer_locked",
            format!("layer '{}' is locked", layer.meta.name),
        ));
    }
    if !layer.meta.visible {
        return Err((
            "layer_hidden",
            format!("layer '{}' is hidden", layer.meta.name),
        ));
    }
    if doc.active_edit_target == LayerEditTarget::Mask && layer.mask.is_some() {
        return Ok(StrokeTarget::LayerMask { layer_id });
    }
    if layer.raster_surface().is_none() {
        return Err((
            "unsupported_layer_kind",
            format!("layer '{}' is not a raster layer", layer.meta.name),
        ));
    }
    Ok(StrokeTarget::LayerPixels { layer_id })
}

/// Computes `dab_bbox ∩ canvas_bounds ∩ selection_bounds`.
fn compute_effective_dab_bbox(
    cx: f32,
    cy: f32,
    size_px: f32,
    canvas_w: u32,
    canvas_h: u32,
    selection: Option<&SelectionMask>,
    target: StrokeTarget,
) -> Option<[i32; 4]> {
    if canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let dab_bbox = if size_px <= 1.25 {
        let px = cx.floor() as i32;
        let py = cy.floor() as i32;
        [px, py, px.saturating_add(1), py.saturating_add(1)]
    } else {
        let r = (size_px * 0.5).max(0.75);
        [
            (cx - r).floor() as i32,
            (cy - r).floor() as i32,
            (cx + r).ceil() as i32 + 1,
            (cy + r).ceil() as i32 + 1,
        ]
    };
    let canvas_bbox = [
        0,
        0,
        canvas_w.min(i32::MAX as u32) as i32,
        canvas_h.min(i32::MAX as u32) as i32,
    ];
    let mut eff = rect_isect(dab_bbox, canvas_bbox)?;
    if target != StrokeTarget::QuickMask
        && let Some(sel) = selection
    {
        let sb = sel.bounds_px()?;
        eff = rect_isect(eff, sb)?;
    }
    Some(eff)
}

#[inline]
fn accumulate_stroke_alpha(
    stroke_alpha: &mut TiledMask,
    px: i32,
    py: i32,
    dab_a: u8,
    flow: f32,
) -> Option<u8> {
    let old_u8 = stroke_alpha.get_alpha(i64::from(px), i64::from(py));
    if old_u8 == 255 {
        return None;
    }
    let old_f = f32::from(old_u8) * INV_255;
    let dab_f = f32::from(dab_a) * INV_255 * flow;
    let new_f = (old_f + (1.0 - old_f) * dab_f).clamp(0.0, 1.0);
    let new_u8 = (new_f * 255.0).round().clamp(0.0, 255.0) as u8;
    if new_u8 == old_u8 {
        return None;
    }
    let (c, lx, ly) = pixel_to_tile(i64::from(px), i64::from(py));
    let buf = stroke_alpha.get_or_create_tile_mut(c);
    buf[ly * TSU + lx] = new_u8;
    Some(new_u8)
}

/// Stamps one dab onto `LayerPixels` with 3-way exact clipping and blotch-free Opacity/Flow.
#[allow(clippy::too_many_arguments)]
fn stamp_dab_pixels(
    surface: &mut TiledSurface,
    offset_x: i32,
    offset_y: i32,
    alpha_lock: bool,
    selection: Option<&SelectionMask>,
    session: &mut ActiveStrokeSession,
    cx: f32,
    cy: f32,
    eff: [i32; 4],
) -> bool {
    let params = session.params;
    if params.opacity <= 1e-5 || params.flow <= 1e-5 {
        return false;
    }
    if params.kind == BrushKind::Eraser && alpha_lock {
        return false;
    }
    if params.kind == BrushKind::Brush && params.rgba[3] == 0 {
        return false;
    }

    let single_pixel = params.size_px <= 1.25;
    let r = (params.size_px * 0.5).max(0.75);
    let r_sq = r * r;
    let inv_r_sq_256 = 256.0 / r_sq;
    let src_alpha_scale = f32::from(params.rgba[3]) * INV_255;

    let lx0 = i64::from(eff[0]) - i64::from(offset_x);
    let ly0 = i64::from(eff[1]) - i64::from(offset_y);
    let lx1 = i64::from(eff[2]) - i64::from(offset_x);
    let ly1 = i64::from(eff[3]) - i64::from(offset_y);

    let tx0 = lx0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let ty0 = ly0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let tx1 = (lx1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
    let ty1 = (ly1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;

    let mut sel_reader = selection.map(SelectionReader::new);
    let mut any_written = false;

    for ty in ty0..=ty1 {
        let tile_ly0 = i64::from(ty) * CPU_TILE_SIZE_I64;
        let row_ly0 = ly0.max(tile_ly0);
        let row_ly1 = ly1.min(tile_ly0 + CPU_TILE_SIZE_I64);
        for tx in tx0..=tx1 {
            let coord = TileCoord::new(tx, ty);
            let before_tile: Option<TileEntry> = match session.before_rgba.get(&coord) {
                Some(entry) => entry.clone(),
                None => surface.get_tile(coord).cloned(),
            };
            // Fast O(1) tile skip when empty tile cannot be modified
            if before_tile.is_none() && (params.kind == BrushKind::Eraser || alpha_lock) {
                continue;
            }
            let before_slice: Option<&[u8]> = before_tile.as_ref().map(|e| e.data.as_slice());

            let tile_lx0 = i64::from(tx) * CPU_TILE_SIZE_I64;
            let col_lx0 = lx0.max(tile_lx0);
            let col_lx1 = lx1.min(tile_lx0 + CPU_TILE_SIZE_I64);

            let mut tile_dirty = false;
            let mut dst_buf: Option<&mut Vec<u8>> = None;

            for ly in row_ly0..row_ly1 {
                let py = (ly + i64::from(offset_y)) as i32;
                let dy = (py as f32 + 0.5) - cy;
                let dy_sq = dy * dy;
                if !single_pixel && dy_sq >= r_sq {
                    continue;
                }
                let local_y = (ly - tile_ly0) as usize;
                let row_off = local_y * TSU * 4;

                for lx in col_lx0..col_lx1 {
                    let px = (lx + i64::from(offset_x)) as i32;
                    let dab_a = if single_pixel {
                        255u8
                    } else {
                        let dx = (px as f32 + 0.5) - cx;
                        let dist_sq = dx * dx + dy_sq;
                        if dist_sq >= r_sq {
                            continue;
                        }
                        let idx = ((dist_sq * inv_r_sq_256) as usize).min(256);
                        session.lut[idx]
                    };
                    if dab_a == 0 {
                        continue;
                    }

                    let sel_a = match sel_reader.as_mut() {
                        Some(sr) => {
                            let v = sr.get(px, py);
                            if v == 0 {
                                continue;
                            }
                            v
                        }
                        None => 255,
                    };

                    let local_x = (lx - tile_lx0) as usize;
                    let off = row_off + local_x * 4;

                    let before_px = match before_slice {
                        Some(d) => [d[off], d[off + 1], d[off + 2], d[off + 3]],
                        None => [0, 0, 0, 0],
                    };

                    if (params.kind == BrushKind::Eraser || alpha_lock) && before_px[3] == 0 {
                        continue;
                    }

                    let Some(new_acc) = accumulate_stroke_alpha(
                        &mut session.stroke_alpha,
                        px,
                        py,
                        dab_a,
                        params.flow,
                    ) else {
                        continue;
                    };

                    let eff_op = (f32::from(new_acc) * INV_255)
                        * params.opacity
                        * (f32::from(sel_a) * INV_255);
                    if eff_op <= 1e-5 {
                        continue;
                    }

                    let out = match params.kind {
                        BrushKind::Brush => {
                            let sa = eff_op * src_alpha_scale;
                            if sa <= 1e-5 {
                                continue;
                            }
                            if alpha_lock {
                                let inv = 1.0 - sa;
                                [
                                    (f32::from(params.rgba[0]) * sa + f32::from(before_px[0]) * inv)
                                        .round()
                                        .clamp(0.0, 255.0)
                                        as u8,
                                    (f32::from(params.rgba[1]) * sa + f32::from(before_px[1]) * inv)
                                        .round()
                                        .clamp(0.0, 255.0)
                                        as u8,
                                    (f32::from(params.rgba[2]) * sa + f32::from(before_px[2]) * inv)
                                        .round()
                                        .clamp(0.0, 255.0)
                                        as u8,
                                    before_px[3],
                                ]
                            } else if before_px[3] == 0 {
                                [
                                    params.rgba[0],
                                    params.rgba[1],
                                    params.rgba[2],
                                    (sa * 255.0).round().clamp(0.0, 255.0) as u8,
                                ]
                            } else {
                                let mut px_out = before_px;
                                blend_normal_straight_fast(&mut px_out, params.rgba, sa);
                                px_out
                            }
                        }
                        BrushKind::Eraser => {
                            let out_a = (f32::from(before_px[3]) * (1.0 - eff_op))
                                .round()
                                .clamp(0.0, 255.0) as u8;
                            if out_a == 0 {
                                [0, 0, 0, 0]
                            } else {
                                [before_px[0], before_px[1], before_px[2], out_a]
                            }
                        }
                    };

                    // Snapshot tile before first write
                    let buf = match dst_buf.as_mut() {
                        Some(b) => b,
                        None => {
                            session
                                .before_rgba
                                .entry(coord)
                                .or_insert_with(|| before_tile.clone());
                            dst_buf = Some(surface.get_or_create_tile_mut(coord));
                            dst_buf.as_mut().unwrap()
                        }
                    };
                    buf[off..off + 4].copy_from_slice(&out);
                    tile_dirty = true;
                }
            }
            if tile_dirty {
                any_written = true;
            }
        }
    }

    if any_written {
        let expand = if params.kind == BrushKind::Brush {
            Some([
                eff[0].saturating_sub(offset_x),
                eff[1].saturating_sub(offset_y),
                eff[2].saturating_sub(offset_x),
                eff[3].saturating_sub(offset_y),
            ])
        } else {
            None
        };
        surface.expand_bounds_and_bump(expand);
    }
    any_written
}

/// Stamps one dab onto a `TiledMask` (`LayerMask` or `QuickMask`).
#[allow(clippy::too_many_arguments)]
fn stamp_dab_mask(
    mask: &mut TiledMask,
    offset_x: i32,
    offset_y: i32,
    selection: Option<&SelectionMask>,
    session: &mut ActiveStrokeSession,
    cx: f32,
    cy: f32,
    eff: [i32; 4],
) -> bool {
    let params = session.params;
    if params.opacity <= 1e-5 || params.flow <= 1e-5 {
        return false;
    }
    if params.kind == BrushKind::Brush && params.rgba[3] == 0 {
        return false;
    }

    let target_val: u8 = match params.kind {
        BrushKind::Brush => rgba_to_luma(params.rgba),
        BrushKind::Eraser => 0,
    };
    let src_alpha_scale = match params.kind {
        BrushKind::Brush => f32::from(params.rgba[3]) * INV_255,
        BrushKind::Eraser => 1.0,
    };
    let default_v = mask.default_value();

    let single_pixel = params.size_px <= 1.25;
    let r = (params.size_px * 0.5).max(0.75);
    let r_sq = r * r;
    let inv_r_sq_256 = 256.0 / r_sq;

    let lx0 = i64::from(eff[0]) - i64::from(offset_x);
    let ly0 = i64::from(eff[1]) - i64::from(offset_y);
    let lx1 = i64::from(eff[2]) - i64::from(offset_x);
    let ly1 = i64::from(eff[3]) - i64::from(offset_y);

    let tx0 = lx0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let ty0 = ly0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let tx1 = (lx1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
    let ty1 = (ly1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;

    let mut sel_reader = selection.map(SelectionReader::new);
    let mut any_written = false;

    for ty in ty0..=ty1 {
        let tile_ly0 = i64::from(ty) * CPU_TILE_SIZE_I64;
        let row_ly0 = ly0.max(tile_ly0);
        let row_ly1 = ly1.min(tile_ly0 + CPU_TILE_SIZE_I64);
        for tx in tx0..=tx1 {
            let coord = TileCoord::new(tx, ty);
            let before_tile: Option<MaskTileEntry> = match session.before_mask.get(&coord) {
                Some(entry) => entry.clone(),
                None => mask.get_tile(coord).cloned(),
            };
            // Skip unallocated tile if target_val == default_value
            if before_tile.is_none() && target_val == default_v {
                continue;
            }
            let before_slice: Option<&[u8]> = before_tile.as_ref().map(|e| e.data.as_slice());

            let tile_lx0 = i64::from(tx) * CPU_TILE_SIZE_I64;
            let col_lx0 = lx0.max(tile_lx0);
            let col_lx1 = lx1.min(tile_lx0 + CPU_TILE_SIZE_I64);

            let mut tile_dirty = false;
            let mut dst_buf: Option<&mut Vec<u8>> = None;

            for ly in row_ly0..row_ly1 {
                let py = (ly + i64::from(offset_y)) as i32;
                let dy = (py as f32 + 0.5) - cy;
                let dy_sq = dy * dy;
                if !single_pixel && dy_sq >= r_sq {
                    continue;
                }
                let local_y = (ly - tile_ly0) as usize;
                let row_off = local_y * TSU;

                for lx in col_lx0..col_lx1 {
                    let px = (lx + i64::from(offset_x)) as i32;
                    let dab_a = if single_pixel {
                        255u8
                    } else {
                        let dx = (px as f32 + 0.5) - cx;
                        let dist_sq = dx * dx + dy_sq;
                        if dist_sq >= r_sq {
                            continue;
                        }
                        let idx = ((dist_sq * inv_r_sq_256) as usize).min(256);
                        session.lut[idx]
                    };
                    if dab_a == 0 {
                        continue;
                    }

                    let sel_a = match sel_reader.as_mut() {
                        Some(sr) => {
                            let v = sr.get(px, py);
                            if v == 0 {
                                continue;
                            }
                            v
                        }
                        None => 255,
                    };

                    let local_x = (lx - tile_lx0) as usize;
                    let off = row_off + local_x;

                    let before_v = match before_slice {
                        Some(d) => d[off],
                        None => default_v,
                    };

                    if before_v == target_val {
                        continue;
                    }

                    let Some(new_acc) = accumulate_stroke_alpha(
                        &mut session.stroke_alpha,
                        px,
                        py,
                        dab_a,
                        params.flow,
                    ) else {
                        continue;
                    };

                    let eff_op = (f32::from(new_acc) * INV_255)
                        * params.opacity
                        * src_alpha_scale
                        * (f32::from(sel_a) * INV_255);
                    if eff_op <= 1e-5 {
                        continue;
                    }

                    let out_v = (f32::from(before_v) * (1.0 - eff_op)
                        + f32::from(target_val) * eff_op)
                        .round()
                        .clamp(0.0, 255.0) as u8;

                    let buf = match dst_buf.as_mut() {
                        Some(b) => b,
                        None => {
                            session
                                .before_mask
                                .entry(coord)
                                .or_insert_with(|| before_tile.clone());
                            dst_buf = Some(mask.get_or_create_tile_mut(coord));
                            dst_buf.as_mut().unwrap()
                        }
                    };
                    buf[off] = out_v;
                    tile_dirty = true;
                }
            }
            if tile_dirty {
                any_written = true;
            }
        }
    }

    if any_written {
        mask.bump_content_revision();
    }
    any_written
}

impl EditorDocument {
    fn stamp_dab_into_session(
        &mut self,
        session: &mut ActiveStrokeSession,
        cx: f32,
        cy: f32,
    ) -> Option<[i32; 4]> {
        let eff = compute_effective_dab_bbox(
            cx,
            cy,
            session.params.size_px,
            self.canvas_width,
            self.canvas_height,
            self.selection.as_ref(),
            session.target,
        )?;
        let written = match session.target {
            StrokeTarget::LayerPixels { layer_id } => {
                let pos = self.layers.iter().position(|l| l.meta.id == layer_id)?;
                let ox = self.layers[pos].meta.offset_x;
                let oy = self.layers[pos].meta.offset_y;
                let alpha_lock = self.layers[pos].meta.alpha_lock;
                let sel = self.selection.as_ref();
                let surf = self.layers[pos].raster_surface_mut()?;
                stamp_dab_pixels(surf, ox, oy, alpha_lock, sel, session, cx, cy, eff)
            }
            StrokeTarget::LayerMask { layer_id } => {
                let pos = self.layers.iter().position(|l| l.meta.id == layer_id)?;
                let mox = self.layers[pos].meta.mask_offset_x;
                let moy = self.layers[pos].meta.mask_offset_y;
                let sel = self.selection.as_ref();
                let mask = self.layers[pos].mask.as_mut()?;
                stamp_dab_mask(mask, mox, moy, sel, session, cx, cy, eff)
            }
            StrokeTarget::QuickMask => {
                let mut live = session.quick_mask_live.take()?;
                let written = stamp_dab_mask(&mut live, 0, 0, None, session, cx, cy, eff);
                session.quick_mask_live = Some(live);
                written
            }
        };
        if written {
            session.dirty_union = union_rect(session.dirty_union, eff);
            Some(eff)
        } else {
            None
        }
    }

    /// Begins a live interactive brush/eraser stroke at `start_px` (canvas coordinates).
    /// Stamps the initial dab immediately and marks touched tiles dirty.
    pub fn begin_live_stroke(
        &mut self,
        params: BrushStrokeParams,
        start_px: [f32; 2],
        quick_mask_mode: bool,
    ) -> Result<Option<[i32; 4]>, (&'static str, String)> {
        // If a previous live stroke was somehow left open, cancel it cleanly first.
        if self.active_stroke.is_some() {
            self.cancel_live_stroke();
        }
        let params = sanitize_params(params);
        let target = resolve_stroke_target(self, quick_mask_mode)?;
        let lut = build_falloff_lut(params.size_px, params.hardness);
        let (before_selection, quick_mask_live) = if target == StrokeTarget::QuickMask {
            let live = self
                .selection
                .as_ref()
                .map(|s| s.mask().clone())
                .unwrap_or_else(TiledMask::hide_all);
            (self.selection.clone(), Some(live))
        } else {
            (None, None)
        };

        let mut session = ActiveStrokeSession {
            target,
            params,
            lut,
            last_pos: start_px,
            carry_dist: 0.0,
            recorded_points: vec![start_px],
            dirty_union: None,
            stroke_alpha: TiledMask::hide_all(),
            before_rgba: HashMap::new(),
            before_mask: HashMap::new(),
            before_selection,
            quick_mask_live,
        };

        let touched = self.stamp_dab_into_session(&mut session, start_px[0], start_px[1]);
        if let Some(bbox) = touched {
            if target == StrokeTarget::QuickMask {
                if let Some(live) = session.quick_mask_live.as_ref() {
                    let sel = SelectionMask::from_tiled_mask(
                        live.clone(),
                        self.canvas_width,
                        self.canvas_height,
                    );
                    self.install_selection(sel);
                }
            } else {
                self.dirty_tiles.mark_canvas_rect_dirty(
                    bbox,
                    self.canvas_width,
                    self.canvas_height,
                );
                self.doc_revision += 1;
            }
        }
        self.active_stroke = Some(session);
        Ok(touched)
    }

    /// Appends pointer samples to the active live stroke, interpolating dabs with `spacing` and
    /// `carry_dist`. Returns the canvas-space bounding box touched by this batch.
    pub fn append_live_stroke_points(&mut self, points: &[[f32; 2]]) -> Option<[i32; 4]> {
        let mut session = self.active_stroke.take()?;
        let step = (session.params.size_px * session.params.spacing).max(0.5);
        let mut batch_dirty: Option<[i32; 4]> = None;

        for &pt in points {
            session.recorded_points.push(pt);
            let dx = pt[0] - session.last_pos[0];
            let dy = pt[1] - session.last_pos[1];
            let seg_len = (dx * dx + dy * dy).sqrt();
            if seg_len <= 1e-5 {
                continue;
            }
            let inv_len = 1.0 / seg_len;
            let ux = dx * inv_len;
            let uy = dy * inv_len;
            let mut dist = step - session.carry_dist;
            while dist <= seg_len {
                let dab_x = session.last_pos[0] + ux * dist;
                let dab_y = session.last_pos[1] + uy * dist;
                if let Some(b) = self.stamp_dab_into_session(&mut session, dab_x, dab_y) {
                    batch_dirty = union_rect(batch_dirty, b);
                }
                dist += step;
            }
            session.carry_dist = (seg_len - (dist - step)).max(0.0);
            session.last_pos = pt;
        }

        if let Some(bbox) = batch_dirty {
            if session.target == StrokeTarget::QuickMask {
                if let Some(live) = session.quick_mask_live.as_ref() {
                    let sel = SelectionMask::from_tiled_mask(
                        live.clone(),
                        self.canvas_width,
                        self.canvas_height,
                    );
                    self.install_selection(sel);
                }
            } else {
                self.dirty_tiles.mark_canvas_rect_dirty(
                    bbox,
                    self.canvas_width,
                    self.canvas_height,
                );
                self.doc_revision += 1;
            }
        }
        self.active_stroke = Some(session);
        batch_dirty
    }

    /// Cancels the active live stroke, restoring all touched tiles / selection cleanly with
    /// **0 Undo entries**.
    pub fn cancel_live_stroke(&mut self) -> Option<[i32; 4]> {
        let session = self.active_stroke.take()?;
        match session.target {
            StrokeTarget::LayerPixels { layer_id } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == layer_id) {
                    if let Some(surf) = self.layers[pos].raster_surface_mut() {
                        for (coord, before) in session.before_rgba {
                            surf.set_tile(coord, before);
                        }
                    }
                    if let Some(bbox) = session.dirty_union {
                        self.dirty_tiles.mark_canvas_rect_dirty(
                            bbox,
                            self.canvas_width,
                            self.canvas_height,
                        );
                    }
                    self.doc_revision += 1;
                }
            }
            StrokeTarget::LayerMask { layer_id } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == layer_id) {
                    if let Some(mask) = self.layers[pos].mask.as_mut() {
                        for (coord, before) in session.before_mask {
                            mask.set_tile(coord, before);
                        }
                    }
                    if let Some(bbox) = session.dirty_union {
                        self.dirty_tiles.mark_canvas_rect_dirty(
                            bbox,
                            self.canvas_width,
                            self.canvas_height,
                        );
                    }
                    self.doc_revision += 1;
                }
            }
            StrokeTarget::QuickMask => {
                self.install_selection(session.before_selection);
            }
        }
        session.dirty_union
    }

    /// Commits the active live stroke as a single sparse tile-delta Undo entry and returns the
    /// recorded `(params, points)` for optional Journal logging.
    pub fn commit_live_stroke(&mut self) -> Option<(BrushStrokeParams, Vec<[f32; 2]>)> {
        let session = self.active_stroke.take()?;
        let label = match (session.target, session.params.kind) {
            (StrokeTarget::QuickMask, BrushKind::Brush) => "Quick Mask Brush",
            (StrokeTarget::QuickMask, BrushKind::Eraser) => "Quick Mask Eraser",
            (StrokeTarget::LayerMask { .. }, BrushKind::Brush) => "Mask Brush",
            (StrokeTarget::LayerMask { .. }, BrushKind::Eraser) => "Mask Eraser",
            (StrokeTarget::LayerPixels { .. }, BrushKind::Brush) => "Brush Stroke",
            (StrokeTarget::LayerPixels { .. }, BrushKind::Eraser) => "Eraser Stroke",
        };

        match session.target {
            StrokeTarget::LayerPixels { layer_id } => {
                if !session.before_rgba.is_empty()
                    && let Some(pos) = self.layers.iter().position(|l| l.meta.id == layer_id)
                {
                    let mut coords: Vec<TileCoord> = session.before_rgba.keys().copied().collect();
                    coords.sort_unstable();
                    let mut tiles = Vec::with_capacity(coords.len());
                    if let Some(surf) = self.layers[pos].raster_surface_mut() {
                        surf.trim_transparent_tiles(coords.iter().copied());
                        for coord in coords {
                            let before = session.before_rgba.get(&coord).cloned().flatten();
                            let after = surf.get_tile(coord).cloned();
                            tiles.push((coord, before, after));
                        }
                    }
                    if !tiles.is_empty() {
                        self.layers[pos].thumb_revision += 1;
                        self.doc_revision += 1;
                        self.push_history(HistoryRecord::new(
                            label,
                            HistoryOp::TilePixelDelta { layer_id, tiles },
                            None,
                        ));
                    }
                }
            }
            StrokeTarget::LayerMask { layer_id } => {
                if !session.before_mask.is_empty()
                    && let Some(pos) = self.layers.iter().position(|l| l.meta.id == layer_id)
                {
                    let mut coords: Vec<TileCoord> = session.before_mask.keys().copied().collect();
                    coords.sort_unstable();
                    let mut tiles = Vec::with_capacity(coords.len());
                    if let Some(mask) = self.layers[pos].mask.as_mut() {
                        mask.trim_default_tiles(coords.iter().copied());
                        for coord in coords {
                            let before = session.before_mask.get(&coord).cloned().flatten();
                            let after = mask.get_tile(coord).cloned();
                            tiles.push((coord, before, after));
                        }
                    }
                    if !tiles.is_empty() {
                        self.layers[pos].mask_thumb_revision += 1;
                        self.doc_revision += 1;
                        self.push_history(HistoryRecord::new(
                            label,
                            HistoryOp::TileMaskDelta { layer_id, tiles },
                            None,
                        ));
                    }
                }
            }
            StrokeTarget::QuickMask => {
                if let Some(mut live_mask) = session.quick_mask_live {
                    let coords: Vec<TileCoord> = session.before_mask.keys().copied().collect();
                    live_mask.trim_default_tiles(coords);
                    let new_sel = SelectionMask::from_tiled_mask(
                        live_mask,
                        self.canvas_width,
                        self.canvas_height,
                    );
                    if !session.before_mask.is_empty()
                        && (session.before_selection.is_some() || new_sel.is_some())
                    {
                        self.install_selection(new_sel.clone());
                        if let Some(prev) = &session.before_selection {
                            self.last_selection = Some(prev.clone());
                        }
                        self.push_history(HistoryRecord::new(
                            label,
                            HistoryOp::SetSelection {
                                old: session.before_selection,
                                new: new_sel,
                            },
                            None,
                        ));
                    }
                }
            }
        }

        Some((session.params, session.recorded_points))
    }

    /// Applies a complete brush/eraser stroke atomically (used by `EditorCommand::ApplyBrushStroke`
    /// and deterministic headless replay). Bit-for-bit identical to the live stroke path.
    pub fn apply_brush_stroke_atomic(
        &mut self,
        params: BrushStrokeParams,
        points: &[[f32; 2]],
        quick_mask_mode: bool,
    ) -> Result<(), (&'static str, String)> {
        if points.is_empty() {
            return Ok(());
        }
        self.begin_live_stroke(params, points[0], quick_mask_mode)?;
        if points.len() > 1 {
            self.append_live_stroke_points(&points[1..]);
        }
        self.commit_live_stroke();
        Ok(())
    }
}

// ───────────────────── SharedDocumentStore convenience helpers ─────────────────────

/// Begins a live brush/eraser stroke on `doc_id` with a single write lock.
pub fn begin_live_brush_stroke(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
    params: BrushStrokeParams,
    start_px: [f32; 2],
    quick_mask_mode: bool,
) -> Result<Option<[i32; 4]>, (&'static str, String)> {
    let mut guard = store
        .write()
        .map_err(|_| ("internal_lock_error", "document store poisoned".to_owned()))?;
    let doc = guard
        .get_mut(doc_id)
        .ok_or(("no_active_document", "document not found".to_owned()))?;
    doc.begin_live_stroke(params, start_px, quick_mask_mode)
}

/// Appends pointer samples to the live brush/eraser stroke on `doc_id` with a single write lock.
pub fn append_live_brush_points(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
    points: &[[f32; 2]],
) -> Option<[i32; 4]> {
    let mut guard = store.write().ok()?;
    let doc = guard.get_mut(doc_id)?;
    doc.append_live_stroke_points(points)
}

/// Commits the live brush/eraser stroke on `doc_id` into 1 Undo entry with a single write lock.
pub fn commit_live_brush_stroke(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
) -> Option<(BrushStrokeParams, Vec<[f32; 2]>)> {
    let mut guard = store.write().ok()?;
    let doc = guard.get_mut(doc_id)?;
    doc.commit_live_stroke()
}

/// Cancels the live brush/eraser stroke on `doc_id` with a single write lock (0 Undo entries).
pub fn cancel_live_brush_stroke(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
) -> Option<[i32; 4]> {
    let mut guard = store.write().ok()?;
    let doc = guard.get_mut(doc_id)?;
    doc.cancel_live_stroke()
}

/// Samples a single straight RGBA8 color at canvas pixel `(cx, cy)` for Eyedropper (`I` / `Alt+Click`).
///
/// - `sample_all_layers == true`: composites the 1×1 pixel across all visible layers + canvas background.
/// - `sample_all_layers == false`: reads directly from the active raster layer.
/// - Returns `None` if `(cx, cy)` is outside `[0..canvas_width, 0..canvas_height]` or the document
///   (or active raster layer when `sample_all_layers == false`) is missing.
pub fn sample_document_color(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
    cx: i32,
    cy: i32,
    sample_all_layers: bool,
) -> Option<[u8; 4]> {
    let guard = store.read().ok()?;
    let doc = guard.get(doc_id)?;
    if cx < 0
        || cy < 0
        || cx >= doc.canvas_width.min(i32::MAX as u32) as i32
        || cy >= doc.canvas_height.min(i32::MAX as u32) as i32
    {
        return None;
    }
    if sample_all_layers {
        let mut px = [0u8; 4];
        doc.composite_rect(cx, cy, 1, 1, &mut px);
        Some(px)
    } else {
        let layer_id = doc.active_layer_id?;
        let layer = doc.layers.iter().find(|l| l.meta.id == layer_id)?;
        let surf = layer.raster_surface()?;
        Some(surf.get_pixel(
            i64::from(cx) - i64::from(layer.meta.offset_x),
            i64::from(cy) - i64::from(layer.meta.offset_y),
        ))
    }
}
