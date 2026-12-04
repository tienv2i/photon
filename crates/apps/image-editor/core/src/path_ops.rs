//! Deterministic Vector Path Operations for `LayerContent::Vector`:
//! - Boolean operations (`Union`, `Subtract`, `Intersect`, `Exclude`, `Divide`)
//! - `Stroke to Path` (expand stroke outline into filled path)
//! - `Reverse Path` (exact Bézier subpath reversal)
//! - `Simplify Path` (Ramer-Douglas-Peucker)
//! - `Blend Paths` (N interpolated intermediate objects with geometry + color/stroke lerp)

use std::collections::HashMap;

use editor_protocol::{
    IDENTITY_AFFINE_2D, LayerId, PathBooleanOp, VectorFillRule, VectorGeometry, VectorItem,
    VectorItemId, VectorPathCommand, VectorStrokeStyle,
};

use crate::EditorDocument;
use crate::document::LayerContent;
use crate::history::{HistoryOp, HistoryRecord};
use crate::vector::{geometry_to_bezier_path, geometry_to_subpaths};

/// Flattens a `VectorItem` into closed/open polylines in layer-local coordinates (with `item.transform` applied).
fn item_world_subpaths(item: &VectorItem) -> Vec<(Vec<[f32; 2]>, bool)> {
    geometry_to_subpaths(&item.geometry, item.transform, 1.0)
        .into_iter()
        .map(|sp| {
            (
                sp.points
                    .into_iter()
                    .map(|p| [p[0] as f32, p[1] as f32])
                    .collect(),
                sp.closed,
            )
        })
        .collect()
}

fn subpaths_bounds(subpaths: &[(Vec<[f32; 2]>, bool)]) -> Option<[f32; 4]> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut any = false;
    for (pts, _) in subpaths {
        for p in pts {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
            any = true;
        }
    }
    any.then_some([min_x, min_y, max_x, max_y])
}

/// Even-odd / non-zero point-in-polygon fill test against flattened subpaths.
fn point_in_subpaths(
    x: f32,
    y: f32,
    subpaths: &[(Vec<[f32; 2]>, bool)],
    rule: VectorFillRule,
) -> bool {
    let mut winding: i32 = 0;
    let mut crossings: i32 = 0;
    for (pts, _) in subpaths {
        let n = pts.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            if (a[1] <= y && b[1] > y) || (b[1] <= y && a[1] > y) {
                let t = (y - a[1]) / (b[1] - a[1]);
                let ix = a[0] + t * (b[0] - a[0]);
                if x < ix {
                    crossings += 1;
                    if b[1] > a[1] {
                        winding += 1;
                    } else {
                        winding -= 1;
                    }
                }
            }
        }
    }
    match rule {
        VectorFillRule::EvenOdd => (crossings & 1) != 0,
        VectorFillRule::NonZero => winding != 0,
    }
}

/// Ramer-Douglas-Peucker polyline simplification.
fn rdp_simplify(pts: &[[f32; 2]], eps: f32) -> Vec<[f32; 2]> {
    if pts.len() <= 2 || eps <= 0.0 {
        return pts.to_vec();
    }
    let a = pts[0];
    let b = pts[pts.len() - 1];
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;

    let mut max_d = 0.0_f32;
    let mut max_idx = 0usize;
    for (i, &p) in pts.iter().enumerate().skip(1).take(pts.len() - 2) {
        let d = if len_sq < 1e-8 {
            (p[0] - a[0]).hypot(p[1] - a[1])
        } else {
            ((dy * p[0] - dx * p[1] + b[0] * a[1] - b[1] * a[0]).abs()) / len_sq.sqrt()
        };
        if d > max_d {
            max_d = d;
            max_idx = i;
        }
    }
    if max_d > eps {
        let mut left = rdp_simplify(&pts[..=max_idx], eps);
        let right = rdp_simplify(&pts[max_idx..], eps);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![a, b]
    }
}

/// Extracts closed vector loops from a binary occupancy grid `(gw, gh)` mapped from
/// origin `(ox, oy)` with cell size `step` via boundary-edge chaining + RDP simplification.
fn trace_binary_grid_to_commands(
    grid: &[bool],
    gw: usize,
    gh: usize,
    ox: f32,
    oy: f32,
    step: f32,
    simplify_eps: f32,
) -> Vec<VectorPathCommand> {
    let at = |x: isize, y: isize| -> bool {
        if x < 0 || y < 0 || x >= gw as isize || y >= gh as isize {
            false
        } else {
            grid[(y as usize) * gw + (x as usize)]
        }
    };

    // Directed boundary edges on grid vertices `(vx, vy)` keeping filled region on the right.
    let mut adj: HashMap<(i32, i32), Vec<(i32, i32)>> = HashMap::new();
    for y in 0..gh {
        for x in 0..gw {
            if !grid[y * gw + x] {
                continue;
            }
            let xi = x as i32;
            let yi = y as i32;
            if !at(x as isize, y as isize - 1) {
                adj.entry((xi, yi)).or_default().push((xi + 1, yi));
            }
            if !at(x as isize + 1, y as isize) {
                adj.entry((xi + 1, yi)).or_default().push((xi + 1, yi + 1));
            }
            if !at(x as isize, y as isize + 1) {
                adj.entry((xi + 1, yi + 1)).or_default().push((xi, yi + 1));
            }
            if !at(x as isize - 1, y as isize) {
                adj.entry((xi, yi + 1)).or_default().push((xi, yi));
            }
        }
    }

    let mut commands = Vec::new();
    let mut keys: Vec<(i32, i32)> = adj.keys().copied().collect();
    keys.sort_unstable();

    for start in keys {
        while let Some(next_v) = adj.get_mut(&start).and_then(|v| v.pop()) {
            let mut loop_pts = vec![start, next_v];
            let mut cur = next_v;
            while cur != start {
                let Some(nxt) = adj.get_mut(&cur).and_then(|v| v.pop()) else {
                    break;
                };
                loop_pts.push(nxt);
                cur = nxt;
                if loop_pts.len() > (gw + gh) * 4 {
                    break;
                }
            }
            if loop_pts.len() < 4 {
                continue;
            }
            // Remove collinear grid vertices first
            let mut compact: Vec<[f32; 2]> = Vec::with_capacity(loop_pts.len());
            for &p in &loop_pts[..loop_pts.len() - 1] {
                let world = [ox + p.0 as f32 * step, oy + p.1 as f32 * step];
                if compact.len() >= 2 {
                    let a = compact[compact.len() - 2];
                    let b = compact[compact.len() - 1];
                    let cross =
                        (b[0] - a[0]) * (world[1] - b[1]) - (b[1] - a[1]) * (world[0] - b[0]);
                    if cross.abs() < 1e-4 {
                        *compact.last_mut().unwrap() = world;
                        continue;
                    }
                }
                compact.push(world);
            }
            if compact.len() < 3 {
                continue;
            }
            // Apply RDP simplification along closed ring
            let mut closed_ring = compact;
            closed_ring.push(closed_ring[0]);
            let mut simp = rdp_simplify(&closed_ring, simplify_eps);
            if simp.len() >= 2 && simp.first() == simp.last() {
                simp.pop();
            }
            if simp.len() < 3 {
                continue;
            }
            commands.push(VectorPathCommand::MoveTo {
                x: simp[0][0],
                y: simp[0][1],
            });
            for p in &simp[1..] {
                commands.push(VectorPathCommand::LineTo { x: p[0], y: p[1] });
            }
            commands.push(VectorPathCommand::Close);
        }
    }
    commands
}

/// Evaluates a Boolean operation (`Union`, `Subtract`, `Intersect`, `Exclude`, `Divide`)
/// across `>= 2` selected vector items on `layer_id`.
pub fn boolean_vector_paths_doc(
    doc: &mut EditorDocument,
    layer_id: LayerId,
    item_ids: &[VectorItemId],
    op: PathBooleanOp,
) -> Result<(), (&'static str, String)> {
    if item_ids.len() < 2 {
        return Err((
            "need_two_paths",
            "boolean path operations require at least 2 selected items".to_owned(),
        ));
    }
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
        return Err(("layer_not_found", "layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot edit a locked layer".to_owned()));
    }
    let Some(vdata) = doc.layers[pos].vector_data() else {
        return Err((
            "not_vector_layer",
            "active layer is not a vector layer".to_owned(),
        ));
    };

    // Preserve layer z-order (bottom to top) among selected items
    let selected: Vec<&VectorItem> = vdata
        .items
        .iter()
        .filter(|it| item_ids.contains(&it.id))
        .collect();
    if selected.len() < 2 {
        return Err((
            "need_two_paths",
            "boolean path operations require at least 2 items on the same vector layer".to_owned(),
        ));
    }

    type PolySet = (Vec<(Vec<[f32; 2]>, bool)>, VectorFillRule);
    let poly_sets: Vec<PolySet> = selected
        .iter()
        .map(|it| (item_world_subpaths(it), it.fill_rule))
        .collect();

    let mut union_b: Option<[f32; 4]> = None;
    for (sp, _) in &poly_sets {
        if let Some(b) = subpaths_bounds(sp) {
            union_b = Some(match union_b {
                None => b,
                Some(u) => [
                    u[0].min(b[0]),
                    u[1].min(b[1]),
                    u[2].max(b[2]),
                    u[3].max(b[3]),
                ],
            });
        }
    }
    let Some([bx0, by0, bx1, by1]) = union_b else {
        return Err((
            "empty_path",
            "selected items have empty geometry".to_owned(),
        ));
    };

    let pad = 2.0_f32;
    let ox = bx0 - pad;
    let oy = by0 - pad;
    let bw = (bx1 - bx0 + pad * 2.0).max(2.0);
    let bh = (by1 - by0 + pad * 2.0).max(2.0);
    // Supersample at 0.5 px (capped at 1024 grid cells on longest side for fast interactive response)
    let step = (bw.max(bh) / 1024.0).max(0.5);
    let gw = ((bw / step).ceil() as usize).clamp(2, 1024);
    let gh = ((bh / step).ceil() as usize).clamp(2, 1024);
    let simplify_eps = (step * 0.9).max(0.45);

    let sample_mask = |idx: usize| -> Vec<bool> {
        let (sp, rule) = &poly_sets[idx];
        let mut g = vec![false; gw * gh];
        for y in 0..gh {
            let py = oy + (y as f32 + 0.5) * step;
            for x in 0..gw {
                let px = ox + (x as f32 + 0.5) * step;
                g[y * gw + x] = point_in_subpaths(px, py, sp, *rule);
            }
        }
        g
    };

    let masks: Vec<Vec<bool>> = (0..poly_sets.len()).map(sample_mask).collect();

    let mut new_vdata = vdata.clone();
    let base_item = selected[0].clone();
    let top_item = selected[selected.len() - 1].clone();
    let insert_idx = new_vdata
        .items
        .iter()
        .position(|it| it.id == base_item.id)
        .unwrap_or(0);
    new_vdata.items.retain(|it| !item_ids.contains(&it.id));

    let mut push_result_grid =
        |grid: &[bool], template: &VectorItem, suffix: &str, idx_off: usize| {
            let cmds = trace_binary_grid_to_commands(grid, gw, gh, ox, oy, step, simplify_eps);
            if cmds.is_empty() {
                return;
            }
            let next_id = VectorItemId(new_vdata.next_item_id);
            new_vdata.next_item_id += 1;
            let item = VectorItem {
                id: next_id,
                name: Some(format!(
                    "{} ({suffix})",
                    template.name.as_deref().unwrap_or("Path")
                )),
                visible: true,
                locked: false,
                geometry: VectorGeometry::Path {
                    commands: cmds,
                    closed: true,
                },
                fill_rgba: template.fill_rgba,
                fill_rule: VectorFillRule::EvenOdd,
                stroke: template.stroke.clone(),
                transform: IDENTITY_AFFINE_2D,
            };
            let at = (insert_idx + idx_off).min(new_vdata.items.len());
            new_vdata.items.insert(at, item);
        };

    match op {
        PathBooleanOp::Union => {
            let mut out = vec![false; gw * gh];
            for m in &masks {
                for i in 0..out.len() {
                    out[i] |= m[i];
                }
            }
            push_result_grid(&out, &base_item, "Union", 0);
        }
        PathBooleanOp::Subtract => {
            // Base item minus all upper selected items
            let mut out = masks[0].clone();
            for m in &masks[1..] {
                for i in 0..out.len() {
                    if m[i] {
                        out[i] = false;
                    }
                }
            }
            push_result_grid(&out, &base_item, "Subtract", 0);
        }
        PathBooleanOp::Intersect => {
            let mut out = masks[0].clone();
            for m in &masks[1..] {
                for i in 0..out.len() {
                    out[i] &= m[i];
                }
            }
            push_result_grid(&out, &base_item, "Intersect", 0);
        }
        PathBooleanOp::Exclude => {
            let mut out = vec![false; gw * gh];
            for m in &masks {
                for i in 0..out.len() {
                    out[i] ^= m[i];
                }
            }
            push_result_grid(&out, &base_item, "Exclude", 0);
        }
        PathBooleanOp::Divide => {
            let a = &masks[0];
            let mut b = vec![false; gw * gh];
            for m in &masks[1..] {
                for i in 0..b.len() {
                    b[i] |= m[i];
                }
            }
            let a_only: Vec<bool> = (0..a.len()).map(|i| a[i] && !b[i]).collect();
            let b_only: Vec<bool> = (0..a.len()).map(|i| b[i] && !a[i]).collect();
            let both: Vec<bool> = (0..a.len()).map(|i| a[i] && b[i]).collect();
            push_result_grid(&a_only, &base_item, "Part A", 0);
            push_result_grid(&b_only, &top_item, "Part B", 1);
            push_result_grid(&both, &top_item, "Overlap", 2);
        }
    }

    new_vdata.rebuild_cache();
    let old_ox = doc.layers[pos].meta.offset_x;
    let old_oy = doc.layers[pos].meta.offset_y;
    let hist_op = HistoryOp::ReplaceLayerContent {
        layer_id,
        old_content: doc.layers[pos].content.clone(),
        old_offset_x: old_ox,
        old_offset_y: old_oy,
        new_content: LayerContent::Vector(new_vdata),
        new_offset_x: old_ox,
        new_offset_y: old_oy,
    };
    doc.apply_history_op(&hist_op, true);
    doc.push_history(HistoryRecord::new(
        format!("Path {}", op.label()),
        hist_op,
        None,
    ));
    Ok(())
}

#[inline]
fn dist_to_segment_sq(px: f32, py: f32, a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq < 1e-8 {
        0.0
    } else {
        (((px - a[0]) * dx + (py - a[1]) * dy) / len_sq).clamp(0.0, 1.0)
    };
    let qx = a[0] + t * dx;
    let qy = a[1] + t * dy;
    (px - qx) * (px - qx) + (py - qy) * (py - qy)
}

/// Expands a stroked vector item into a filled outline `VectorGeometry::Path`.
pub fn stroke_vector_item_to_path_doc(
    doc: &mut EditorDocument,
    layer_id: LayerId,
    item_id: VectorItemId,
) -> Result<(), (&'static str, String)> {
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
        return Err(("layer_not_found", "layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot edit a locked layer".to_owned()));
    }
    let Some(vdata) = doc.layers[pos].vector_data() else {
        return Err((
            "not_vector_layer",
            "active layer is not a vector layer".to_owned(),
        ));
    };
    let Some(idx) = vdata.items.iter().position(|it| it.id == item_id) else {
        return Err(("item_not_found", "vector item not found".to_owned()));
    };
    let item = &vdata.items[idx];
    let Some(ref stroke) = item.stroke else {
        return Err(("no_stroke", "selected item has no stroke".to_owned()));
    };
    let half_w = (stroke.width_px * 0.5).max(0.5);
    let subpaths = item_world_subpaths(item);
    let Some([bx0, by0, bx1, by1]) = subpaths_bounds(&subpaths) else {
        return Err(("empty_path", "selected item has empty geometry".to_owned()));
    };

    let pad = half_w + 2.0;
    let ox = bx0 - pad;
    let oy = by0 - pad;
    let bw = (bx1 - bx0 + pad * 2.0).max(2.0);
    let bh = (by1 - by0 + pad * 2.0).max(2.0);
    let step = (bw.max(bh) / 1024.0).max(0.5);
    let gw = ((bw / step).ceil() as usize).clamp(2, 1024);
    let gh = ((bh / step).ceil() as usize).clamp(2, 1024);
    let r2 = half_w * half_w;

    let mut grid = vec![false; gw * gh];
    for y in 0..gh {
        let py = oy + (y as f32 + 0.5) * step;
        for x in 0..gw {
            let px = ox + (x as f32 + 0.5) * step;
            let mut hit = false;
            'outer: for (pts, closed) in &subpaths {
                if pts.len() < 2 {
                    continue;
                }
                let segs = if *closed { pts.len() } else { pts.len() - 1 };
                for i in 0..segs {
                    let a = pts[i];
                    let b = pts[(i + 1) % pts.len()];
                    if dist_to_segment_sq(px, py, a, b) <= r2 {
                        hit = true;
                        break 'outer;
                    }
                }
            }
            grid[y * gw + x] = hit;
        }
    }

    let cmds = trace_binary_grid_to_commands(&grid, gw, gh, ox, oy, step, (step * 0.9).max(0.45));
    if cmds.is_empty() {
        return Err((
            "empty_path",
            "stroke expansion produced empty path".to_owned(),
        ));
    }

    let mut new_vdata = vdata.clone();
    new_vdata.items[idx].geometry = VectorGeometry::Path {
        commands: cmds,
        closed: true,
    };
    new_vdata.items[idx].fill_rgba = Some(stroke.rgba);
    new_vdata.items[idx].fill_rule = VectorFillRule::EvenOdd;
    new_vdata.items[idx].stroke = None;
    new_vdata.items[idx].transform = IDENTITY_AFFINE_2D;
    new_vdata.rebuild_cache();

    let old_ox = doc.layers[pos].meta.offset_x;
    let old_oy = doc.layers[pos].meta.offset_y;
    let hist_op = HistoryOp::ReplaceLayerContent {
        layer_id,
        old_content: doc.layers[pos].content.clone(),
        old_offset_x: old_ox,
        old_offset_y: old_oy,
        new_content: LayerContent::Vector(new_vdata),
        new_offset_x: old_ox,
        new_offset_y: old_oy,
    };
    doc.apply_history_op(&hist_op, true);
    doc.push_history(HistoryRecord::new("Stroke to Path", hist_op, None));
    Ok(())
}

/// Reverses the direction / winding of a vector item's path (lossless Bézier reversal).
pub fn reverse_vector_path_doc(
    doc: &mut EditorDocument,
    layer_id: LayerId,
    item_id: VectorItemId,
) -> Result<(), (&'static str, String)> {
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
        return Err(("layer_not_found", "layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot edit a locked layer".to_owned()));
    }
    let Some(vdata) = doc.layers[pos].vector_data() else {
        return Err((
            "not_vector_layer",
            "active layer is not a vector layer".to_owned(),
        ));
    };
    let Some(idx) = vdata.items.iter().position(|it| it.id == item_id) else {
        return Err(("item_not_found", "vector item not found".to_owned()));
    };

    let (cmds, closed_flag) = geometry_to_bezier_path(&vdata.items[idx].geometry);
    // Split into subpaths and reverse each segment list
    #[derive(Clone)]
    enum Seg {
        Line([f32; 2], [f32; 2]),
        Cubic([f32; 2], [f32; 2], [f32; 2], [f32; 2]),
    }
    let mut subpaths: Vec<(Vec<Seg>, bool)> = Vec::new();
    let mut cur_segs: Vec<Seg> = Vec::new();
    let mut start_pt = [0.0f32, 0.0];
    let mut cur_pt = [0.0f32, 0.0];
    let mut has_start = false;
    for cmd in cmds {
        match cmd {
            VectorPathCommand::MoveTo { x, y } => {
                if !cur_segs.is_empty() {
                    subpaths.push((std::mem::take(&mut cur_segs), false));
                }
                start_pt = [x, y];
                cur_pt = [x, y];
                has_start = true;
            }
            VectorPathCommand::LineTo { x, y } => {
                if has_start {
                    cur_segs.push(Seg::Line(cur_pt, [x, y]));
                    cur_pt = [x, y];
                }
            }
            VectorPathCommand::CubicTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } => {
                if has_start {
                    cur_segs.push(Seg::Cubic(cur_pt, [cx1, cy1], [cx2, cy2], [x, y]));
                    cur_pt = [x, y];
                }
            }
            VectorPathCommand::Close => {
                if has_start {
                    if (cur_pt[0] - start_pt[0]).hypot(cur_pt[1] - start_pt[1]) > 1e-4 {
                        cur_segs.push(Seg::Line(cur_pt, start_pt));
                    }
                    if !cur_segs.is_empty() {
                        subpaths.push((std::mem::take(&mut cur_segs), true));
                    }
                    cur_pt = start_pt;
                }
            }
        }
    }
    if !cur_segs.is_empty() {
        subpaths.push((cur_segs, closed_flag));
    }

    let mut reversed_cmds = Vec::new();
    for (segs, is_closed) in subpaths {
        let Some(last_seg) = segs.last() else {
            continue;
        };
        let end_pt = match *last_seg {
            Seg::Line(_, p1) | Seg::Cubic(_, _, _, p1) => p1,
        };
        reversed_cmds.push(VectorPathCommand::MoveTo {
            x: end_pt[0],
            y: end_pt[1],
        });
        for seg in segs.into_iter().rev() {
            match seg {
                Seg::Line(p0, _) => {
                    reversed_cmds.push(VectorPathCommand::LineTo { x: p0[0], y: p0[1] })
                }
                Seg::Cubic(p0, c1, c2, _) => reversed_cmds.push(VectorPathCommand::CubicTo {
                    cx1: c2[0],
                    cy1: c2[1],
                    cx2: c1[0],
                    cy2: c1[1],
                    x: p0[0],
                    y: p0[1],
                }),
            }
        }
        if is_closed {
            reversed_cmds.push(VectorPathCommand::Close);
        }
    }

    let mut new_vdata = vdata.clone();
    new_vdata.items[idx].geometry = VectorGeometry::Path {
        commands: reversed_cmds,
        closed: closed_flag,
    };
    new_vdata.rebuild_cache();

    let old_ox = doc.layers[pos].meta.offset_x;
    let old_oy = doc.layers[pos].meta.offset_y;
    let hist_op = HistoryOp::ReplaceLayerContent {
        layer_id,
        old_content: doc.layers[pos].content.clone(),
        old_offset_x: old_ox,
        old_offset_y: old_oy,
        new_content: LayerContent::Vector(new_vdata),
        new_offset_x: old_ox,
        new_offset_y: old_oy,
    };
    doc.apply_history_op(&hist_op, true);
    doc.push_history(HistoryRecord::new("Reverse Path", hist_op, None));
    Ok(())
}

/// Simplifies a vector item's path using Ramer-Douglas-Peucker (`tolerance_px`).
pub fn simplify_vector_path_doc(
    doc: &mut EditorDocument,
    layer_id: LayerId,
    item_id: VectorItemId,
    tolerance_px: f32,
) -> Result<(), (&'static str, String)> {
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
        return Err(("layer_not_found", "layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot edit a locked layer".to_owned()));
    }
    let Some(vdata) = doc.layers[pos].vector_data() else {
        return Err((
            "not_vector_layer",
            "active layer is not a vector layer".to_owned(),
        ));
    };
    let Some(idx) = vdata.items.iter().position(|it| it.id == item_id) else {
        return Err(("item_not_found", "vector item not found".to_owned()));
    };

    let eps = tolerance_px.clamp(0.1, 64.0);
    let subpaths = geometry_to_subpaths(&vdata.items[idx].geometry, IDENTITY_AFFINE_2D, 1.0);
    let mut cmds = Vec::new();
    let mut any_closed = false;
    for sp in subpaths {
        let pts: Vec<[f32; 2]> = sp
            .points
            .into_iter()
            .map(|p| [p[0] as f32, p[1] as f32])
            .collect();
        let closed = sp.closed;
        if pts.len() < 2 {
            continue;
        }
        let mut ring = pts;
        if closed {
            ring.push(ring[0]);
            any_closed = true;
        }
        let mut simp = rdp_simplify(&ring, eps);
        if closed && simp.len() >= 2 && simp.first() == simp.last() {
            simp.pop();
        }
        if simp.len() < 2 {
            continue;
        }
        cmds.push(VectorPathCommand::MoveTo {
            x: simp[0][0],
            y: simp[0][1],
        });
        for p in &simp[1..] {
            cmds.push(VectorPathCommand::LineTo { x: p[0], y: p[1] });
        }
        if closed {
            cmds.push(VectorPathCommand::Close);
        }
    }
    if cmds.is_empty() {
        return Err(("empty_path", "cannot simplify empty path".to_owned()));
    }

    let mut new_vdata = vdata.clone();
    new_vdata.items[idx].geometry = VectorGeometry::Path {
        commands: cmds,
        closed: any_closed,
    };
    new_vdata.rebuild_cache();

    let old_ox = doc.layers[pos].meta.offset_x;
    let old_oy = doc.layers[pos].meta.offset_y;
    let hist_op = HistoryOp::ReplaceLayerContent {
        layer_id,
        old_content: doc.layers[pos].content.clone(),
        old_offset_x: old_ox,
        old_offset_y: old_oy,
        new_content: LayerContent::Vector(new_vdata),
        new_offset_x: old_ox,
        new_offset_y: old_oy,
    };
    doc.apply_history_op(&hist_op, true);
    doc.push_history(HistoryRecord::new("Simplify Path", hist_op, None));
    Ok(())
}

/// Resamples a polyline to `n` arc-length-uniform points.
fn resample_polyline(pts: &[[f32; 2]], closed: bool, n: usize) -> Vec<[f32; 2]> {
    if pts.is_empty() || n == 0 {
        return Vec::new();
    }
    if pts.len() == 1 {
        return vec![pts[0]; n];
    }
    let mut ring = pts.to_vec();
    if closed {
        ring.push(pts[0]);
    }
    let mut cum = Vec::with_capacity(ring.len());
    cum.push(0.0_f32);
    for w in ring.windows(2) {
        let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        cum.push(cum.last().copied().unwrap_or(0.0) + d);
    }
    let total = cum.last().copied().unwrap_or(0.0);
    if total < 1e-5 {
        return vec![pts[0]; n];
    }
    let mut out = Vec::with_capacity(n);
    let denom = if closed {
        n as f32
    } else {
        (n - 1).max(1) as f32
    };
    let mut seg = 0usize;
    for i in 0..n {
        let target = (i as f32 / denom) * total;
        while seg + 1 < cum.len() - 1 && cum[seg + 1] < target {
            seg += 1;
        }
        let span = (cum[seg + 1] - cum[seg]).max(1e-6);
        let t = ((target - cum[seg]) / span).clamp(0.0, 1.0);
        let a = ring[seg];
        let b = ring[seg + 1];
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let inv = 1.0 - t;
    [
        (f32::from(a[0]) * inv + f32::from(b[0]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[1]) * inv + f32::from(b[1]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[2]) * inv + f32::from(b[2]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[3]) * inv + f32::from(b[3]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

/// Generates `steps` interpolated intermediate vector paths blending geometry and colors
/// between `item_a` and `item_b`.
pub fn blend_vector_items_doc(
    doc: &mut EditorDocument,
    layer_id: LayerId,
    item_a: VectorItemId,
    item_b: VectorItemId,
    steps: u32,
) -> Result<(), (&'static str, String)> {
    let steps = steps.clamp(1, 64);
    let Some(pos) = doc.layers.iter().position(|l| l.meta.id == layer_id) else {
        return Err(("layer_not_found", "layer not found".to_owned()));
    };
    if doc.layers[pos].meta.locked {
        return Err(("layer_locked", "cannot edit a locked layer".to_owned()));
    }
    let Some(vdata) = doc.layers[pos].vector_data() else {
        return Err((
            "not_vector_layer",
            "active layer is not a vector layer".to_owned(),
        ));
    };
    let Some(ia) = vdata.items.iter().position(|it| it.id == item_a) else {
        return Err(("item_not_found", "first blend item not found".to_owned()));
    };
    let Some(ib) = vdata.items.iter().position(|it| it.id == item_b) else {
        return Err(("item_not_found", "second blend item not found".to_owned()));
    };
    if ia == ib {
        return Err((
            "need_two_paths",
            "blend requires two distinct items".to_owned(),
        ));
    }

    let a = vdata.items[ia].clone();
    let b = vdata.items[ib].clone();
    let sp_a = item_world_subpaths(&a);
    let sp_b = item_world_subpaths(&b);
    let Some((pts_a, closed_a)) = sp_a.first() else {
        return Err((
            "empty_path",
            "first blend item has empty geometry".to_owned(),
        ));
    };
    let Some((pts_b, closed_b)) = sp_b.first() else {
        return Err((
            "empty_path",
            "second blend item has empty geometry".to_owned(),
        ));
    };

    let sample_n = 64usize;
    let closed = *closed_a || *closed_b;
    let ra = resample_polyline(pts_a, *closed_a, sample_n);
    let rb = resample_polyline(pts_b, *closed_b, sample_n);

    let mut new_vdata = vdata.clone();
    let insert_pos = ia.max(ib);
    for s in 1..=steps {
        let t = s as f32 / (steps + 1) as f32;
        let mut cmds = Vec::with_capacity(sample_n + 1);
        for i in 0..sample_n {
            let x = ra[i][0] + (rb[i][0] - ra[i][0]) * t;
            let y = ra[i][1] + (rb[i][1] - ra[i][1]) * t;
            if i == 0 {
                cmds.push(VectorPathCommand::MoveTo { x, y });
            } else {
                cmds.push(VectorPathCommand::LineTo { x, y });
            }
        }
        if closed {
            cmds.push(VectorPathCommand::Close);
        }
        let fill_rgba = match (a.fill_rgba, b.fill_rgba) {
            (Some(ca), Some(cb)) => Some(lerp_rgba(ca, cb, t)),
            (Some(ca), None) => Some(lerp_rgba(ca, [ca[0], ca[1], ca[2], 0], t)),
            (None, Some(cb)) => Some(lerp_rgba([cb[0], cb[1], cb[2], 0], cb, t)),
            (None, None) => None,
        };
        let stroke = match (&a.stroke, &b.stroke) {
            (Some(sa), Some(sb)) => Some(VectorStrokeStyle {
                rgba: lerp_rgba(sa.rgba, sb.rgba, t),
                width_px: sa.width_px + (sb.width_px - sa.width_px) * t,
                ..sa.clone()
            }),
            (Some(sa), None) => Some(VectorStrokeStyle {
                rgba: lerp_rgba(sa.rgba, [sa.rgba[0], sa.rgba[1], sa.rgba[2], 0], t),
                ..sa.clone()
            }),
            (None, Some(sb)) => Some(VectorStrokeStyle {
                rgba: lerp_rgba([sb.rgba[0], sb.rgba[1], sb.rgba[2], 0], sb.rgba, t),
                ..sb.clone()
            }),
            (None, None) => None,
        };
        let next_id = VectorItemId(new_vdata.next_item_id);
        new_vdata.next_item_id += 1;
        new_vdata.items.insert(
            insert_pos + (s as usize - 1),
            VectorItem {
                id: next_id,
                name: Some(format!("Blend {s}")),
                visible: true,
                locked: false,
                geometry: VectorGeometry::Path {
                    commands: cmds,
                    closed,
                },
                fill_rgba,
                fill_rule: a.fill_rule,
                stroke,
                transform: IDENTITY_AFFINE_2D,
            },
        );
    }
    new_vdata.rebuild_cache();

    let old_ox = doc.layers[pos].meta.offset_x;
    let old_oy = doc.layers[pos].meta.offset_y;
    let hist_op = HistoryOp::ReplaceLayerContent {
        layer_id,
        old_content: doc.layers[pos].content.clone(),
        old_offset_x: old_ox,
        old_offset_y: old_oy,
        new_content: LayerContent::Vector(new_vdata),
        new_offset_x: old_ox,
        new_offset_y: old_oy,
    };
    doc.apply_history_op(&hist_op, true);
    doc.push_history(HistoryRecord::new(
        format!("Blend Paths ({steps} steps)"),
        hist_op,
        None,
    ));
    Ok(())
}
