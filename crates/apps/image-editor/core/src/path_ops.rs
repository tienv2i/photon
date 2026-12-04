//! Deterministic Vector Path Operations for `LayerContent::Vector`:
//! - Boolean operations (`Union`, `Subtract`, `Intersect`, `Exclude`, `Divide`)
//! - `Stroke to Path` (expand stroke outline into filled path)
//! - `Reverse Path` (exact Bézier subpath reversal)
//! - `Simplify Path` (Ramer-Douglas-Peucker)
//! - `Blend Paths` (N interpolated intermediate objects with geometry + color/stroke lerp)

use std::collections::HashMap;

use editor_protocol::{
    IDENTITY_AFFINE_2D, LayerId, PathBooleanOp, PathNodeOp, VectorFillRule, VectorGeometry,
    VectorItem, VectorItemId, VectorPathCommand, VectorPathNodeRef, VectorStrokeStyle,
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

fn cmd_anchor_pt(cmd: &VectorPathCommand) -> Option<[f32; 2]> {
    match *cmd {
        VectorPathCommand::MoveTo { x, y }
        | VectorPathCommand::LineTo { x, y }
        | VectorPathCommand::CubicTo { x, y, .. } => Some([x, y]),
        VectorPathCommand::Close => None,
    }
}

fn anchor_cmd_indices(cmds: &[VectorPathCommand]) -> Vec<usize> {
    cmds.iter()
        .enumerate()
        .filter_map(|(i, c)| cmd_anchor_pt(c).map(|_| i))
        .collect()
}

fn transform_path_cmds(cmds: &[VectorPathCommand], m: [f64; 6]) -> Vec<VectorPathCommand> {
    let tf = |x: f32, y: f32| -> (f32, f32) {
        let p = crate::apply_affine_point(m, [f64::from(x), f64::from(y)]);
        (p[0] as f32, p[1] as f32)
    };
    cmds.iter()
        .map(|c| match *c {
            VectorPathCommand::MoveTo { x, y } => {
                let (nx, ny) = tf(x, y);
                VectorPathCommand::MoveTo { x: nx, y: ny }
            }
            VectorPathCommand::LineTo { x, y } => {
                let (nx, ny) = tf(x, y);
                VectorPathCommand::LineTo { x: nx, y: ny }
            }
            VectorPathCommand::CubicTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } => {
                let (ncx1, ncy1) = tf(cx1, cy1);
                let (ncx2, ncy2) = tf(cx2, cy2);
                let (nx, ny) = tf(x, y);
                VectorPathCommand::CubicTo {
                    cx1: ncx1,
                    cy1: ncy1,
                    cx2: ncx2,
                    cy2: ncy2,
                    x: nx,
                    y: ny,
                }
            }
            VectorPathCommand::Close => VectorPathCommand::Close,
        })
        .collect()
}

fn reverse_single_subpath(cmds: &[VectorPathCommand]) -> Vec<VectorPathCommand> {
    #[derive(Clone)]
    enum Seg {
        Line([f32; 2], [f32; 2]),
        Cubic([f32; 2], [f32; 2], [f32; 2], [f32; 2]),
    }
    let mut segs = Vec::new();
    let mut cur = [0.0f32, 0.0];
    let mut has_cur = false;
    for cmd in cmds {
        match *cmd {
            VectorPathCommand::MoveTo { x, y } => {
                cur = [x, y];
                has_cur = true;
            }
            VectorPathCommand::LineTo { x, y } if has_cur => {
                segs.push(Seg::Line(cur, [x, y]));
                cur = [x, y];
            }
            VectorPathCommand::CubicTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } if has_cur => {
                segs.push(Seg::Cubic(cur, [cx1, cy1], [cx2, cy2], [x, y]));
                cur = [x, y];
            }
            _ => {}
        }
    }
    if segs.is_empty() {
        return cmds.to_vec();
    }
    let mut out = Vec::with_capacity(segs.len() + 1);
    let end = match segs.last().unwrap() {
        Seg::Line(_, p1) | Seg::Cubic(_, _, _, p1) => *p1,
    };
    out.push(VectorPathCommand::MoveTo {
        x: end[0],
        y: end[1],
    });
    for seg in segs.into_iter().rev() {
        match seg {
            Seg::Line(p0, _) => out.push(VectorPathCommand::LineTo { x: p0[0], y: p0[1] }),
            Seg::Cubic(p0, c1, c2, _) => out.push(VectorPathCommand::CubicTo {
                cx1: c2[0],
                cy1: c2[1],
                cx2: c1[0],
                cy2: c1[1],
                x: p0[0],
                y: p0[1],
            }),
        }
    }
    out
}

/// Applies a node-level Bézier path operation (`Delete`, `AddMidpoint`, `ToCorner`, `ToSmooth`,
/// `RoundCorner`, `Join`, `Break`) across the selected `nodes` on `layer_id` as one atomic Undo step.
pub fn edit_vector_path_nodes(
    doc: &mut EditorDocument,
    layer_id: LayerId,
    nodes: &[VectorPathNodeRef],
    node_op: PathNodeOp,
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
    let layer_nodes: Vec<VectorPathNodeRef> = nodes
        .iter()
        .copied()
        .filter(|n| n.layer_id == layer_id && n.slot == 0)
        .collect();
    if layer_nodes.is_empty() {
        return Err((
            "no_nodes_selected",
            "select at least one path node".to_owned(),
        ));
    }

    let mut new_vdata = vdata.clone();
    let mut changed = false;

    match node_op {
        PathNodeOp::Join => {
            if layer_nodes.len() < 2 {
                return Err(("need_two_nodes", "select 2 path nodes to join".to_owned()));
            }
            let a = layer_nodes[0];
            let b = layer_nodes[1];
            if a.item_id == b.item_id {
                if let Some(item) = new_vdata.items.iter_mut().find(|it| it.id == a.item_id) {
                    let (mut cmds, closed) = geometry_to_bezier_path(&item.geometry);
                    if !closed {
                        if !matches!(cmds.last(), Some(VectorPathCommand::Close)) {
                            cmds.push(VectorPathCommand::Close);
                        }
                        item.geometry = VectorGeometry::Path {
                            commands: cmds,
                            closed: true,
                        };
                        changed = true;
                    }
                }
            } else {
                let idx_a = new_vdata.items.iter().position(|it| it.id == a.item_id);
                let idx_b = new_vdata.items.iter().position(|it| it.id == b.item_id);
                if let (Some(ia), Some(ib)) = (idx_a, idx_b) {
                    let item_a = new_vdata.items[ia].clone();
                    let item_b = new_vdata.items[ib].clone();
                    let (raw_a, _) = geometry_to_bezier_path(&item_a.geometry);
                    let (raw_b, _) = geometry_to_bezier_path(&item_b.geometry);
                    let mut cmds_a = transform_path_cmds(&raw_a, item_a.transform);
                    let mut cmds_b = transform_path_cmds(&raw_b, item_b.transform);
                    cmds_a.retain(|c| !matches!(c, VectorPathCommand::Close));
                    cmds_b.retain(|c| !matches!(c, VectorPathCommand::Close));
                    let anch_a = anchor_cmd_indices(&cmds_a);
                    if anch_a.first().copied() == Some(a.cmd_idx) && anch_a.len() > 1 {
                        cmds_a = reverse_single_subpath(&cmds_a);
                    }
                    let anch_b = anchor_cmd_indices(&cmds_b);
                    if anch_b.last().copied() == Some(b.cmd_idx) && anch_b.len() > 1 {
                        cmds_b = reverse_single_subpath(&cmds_b);
                    }
                    let end_a = cmds_a.iter().rev().find_map(cmd_anchor_pt);
                    let start_b = cmds_b.iter().find_map(cmd_anchor_pt);
                    let mut merged = cmds_a;
                    for (bi, cmd) in cmds_b.into_iter().enumerate() {
                        if bi == 0
                            && let VectorPathCommand::MoveTo { x, y } = cmd
                        {
                            let coincident = end_a
                                .is_some_and(|ea| (ea[0] - x).hypot(ea[1] - y) <= 0.5)
                                && start_b.is_some();
                            if !coincident {
                                merged.push(VectorPathCommand::LineTo { x, y });
                            }
                        } else {
                            merged.push(cmd);
                        }
                    }
                    new_vdata.items[ia].geometry = VectorGeometry::Path {
                        commands: merged,
                        closed: false,
                    };
                    new_vdata.items[ia].transform = IDENTITY_AFFINE_2D;
                    new_vdata.items.remove(ib);
                    changed = true;
                }
            }
        }
        PathNodeOp::Break => {
            let target = layer_nodes[0];
            if let Some(idx) = new_vdata
                .items
                .iter()
                .position(|it| it.id == target.item_id)
            {
                let item = new_vdata.items[idx].clone();
                let (mut cmds, closed) = geometry_to_bezier_path(&item.geometry);
                cmds.retain(|c| !matches!(c, VectorPathCommand::Close));
                let anchors = anchor_cmd_indices(&cmds);
                if let Some(ai_pos) = anchors.iter().position(|&ci| ci == target.cmd_idx) {
                    if closed && anchors.len() >= 2 {
                        let split_pt = cmd_anchor_pt(&cmds[target.cmd_idx]).unwrap_or([0.0, 0.0]);
                        let mut reopened = Vec::with_capacity(cmds.len() + 1);
                        reopened.push(VectorPathCommand::MoveTo {
                            x: split_pt[0],
                            y: split_pt[1],
                        });
                        for cmd in cmds.iter().skip(target.cmd_idx + 1) {
                            reopened.push(*cmd);
                        }
                        if target.cmd_idx > 0 {
                            if let Some(p0) = cmd_anchor_pt(&cmds[0]) {
                                reopened.push(VectorPathCommand::LineTo { x: p0[0], y: p0[1] });
                            }
                            for cmd in cmds.iter().take(target.cmd_idx + 1).skip(1) {
                                reopened.push(*cmd);
                            }
                        }
                        new_vdata.items[idx].geometry = VectorGeometry::Path {
                            commands: reopened,
                            closed: false,
                        };
                        changed = true;
                    } else if !closed && ai_pos > 0 && ai_pos + 1 < anchors.len() {
                        let ci = target.cmd_idx;
                        let split_pt = cmd_anchor_pt(&cmds[ci]).unwrap_or([0.0, 0.0]);
                        let first_cmds = cmds[..=ci].to_vec();
                        let mut second_cmds = Vec::with_capacity(cmds.len() - ci);
                        second_cmds.push(VectorPathCommand::MoveTo {
                            x: split_pt[0],
                            y: split_pt[1],
                        });
                        second_cmds.extend_from_slice(&cmds[(ci + 1)..]);

                        new_vdata.items[idx].geometry = VectorGeometry::Path {
                            commands: first_cmds,
                            closed: false,
                        };
                        let next_id = VectorItemId(new_vdata.next_item_id);
                        new_vdata.next_item_id += 1;
                        let mut second_item = item;
                        second_item.id = next_id;
                        second_item.name = second_item.name.map(|n| format!("{n} (Split)"));
                        second_item.geometry = VectorGeometry::Path {
                            commands: second_cmds,
                            closed: false,
                        };
                        new_vdata.items.insert(idx + 1, second_item);
                        changed = true;
                    }
                }
            }
        }
        PathNodeOp::DeleteSegment => {
            if layer_nodes.len() < 2 {
                return Err((
                    "need_two_nodes",
                    "select 2 adjacent path nodes to delete the segment between them".to_owned(),
                ));
            }
            let a = layer_nodes[0];
            let b = layer_nodes[1];
            if a.item_id != b.item_id {
                return Err((
                    "different_items",
                    "selected nodes must belong to the same path".to_owned(),
                ));
            }
            if let Some(idx) = new_vdata.items.iter().position(|it| it.id == a.item_id) {
                let item = new_vdata.items[idx].clone();
                let (mut cmds, closed) = geometry_to_bezier_path(&item.geometry);
                cmds.retain(|c| !matches!(c, VectorPathCommand::Close));
                let anchors = anchor_cmd_indices(&cmds);
                let n = anchors.len();
                if n >= 2
                    && let (Some(pa), Some(pb)) = (
                        anchors.iter().position(|&ci| ci == a.cmd_idx),
                        anchors.iter().position(|&ci| ci == b.cmd_idx),
                    )
                {
                    let is_closing_edge =
                        closed && ((pa == n - 1 && pb == 0) || (pb == n - 1 && pa == 0));
                    let adj = if pa + 1 == pb {
                        Some((pa, pb))
                    } else if pb + 1 == pa {
                        Some((pb, pa))
                    } else {
                        None
                    };
                    if is_closing_edge {
                        new_vdata.items[idx].geometry = VectorGeometry::Path {
                            commands: cmds,
                            closed: false,
                        };
                        changed = true;
                    } else if let Some((lo, hi)) = adj {
                        let lo_ci = anchors[lo];
                        let hi_ci = anchors[hi];
                        if closed {
                            let start_pt = cmd_anchor_pt(&cmds[hi_ci]).unwrap_or([0.0, 0.0]);
                            let mut reopened = Vec::with_capacity(cmds.len());
                            reopened.push(VectorPathCommand::MoveTo {
                                x: start_pt[0],
                                y: start_pt[1],
                            });
                            for cmd in cmds.iter().skip(hi_ci + 1) {
                                reopened.push(*cmd);
                            }
                            if let Some(p0) = cmd_anchor_pt(&cmds[0]) {
                                reopened.push(VectorPathCommand::LineTo { x: p0[0], y: p0[1] });
                            }
                            for cmd in cmds.iter().take(lo_ci + 1).skip(1) {
                                reopened.push(*cmd);
                            }
                            new_vdata.items[idx].geometry = VectorGeometry::Path {
                                commands: reopened,
                                closed: false,
                            };
                            changed = true;
                        } else {
                            let left_cmds = cmds[..=lo_ci].to_vec();
                            let right_start = cmd_anchor_pt(&cmds[hi_ci]).unwrap_or([0.0, 0.0]);
                            let mut right_cmds = Vec::with_capacity(cmds.len() - hi_ci);
                            right_cmds.push(VectorPathCommand::MoveTo {
                                x: right_start[0],
                                y: right_start[1],
                            });
                            right_cmds.extend_from_slice(&cmds[(hi_ci + 1)..]);

                            let keep_left = anchor_cmd_indices(&left_cmds).len() >= 2;
                            let keep_right = anchor_cmd_indices(&right_cmds).len() >= 2;
                            match (keep_left, keep_right) {
                                (true, true) => {
                                    new_vdata.items[idx].geometry = VectorGeometry::Path {
                                        commands: left_cmds,
                                        closed: false,
                                    };
                                    let next_id = VectorItemId(new_vdata.next_item_id);
                                    new_vdata.next_item_id += 1;
                                    let mut right_item = item;
                                    right_item.id = next_id;
                                    right_item.name =
                                        right_item.name.map(|nm| format!("{nm} (Split)"));
                                    right_item.geometry = VectorGeometry::Path {
                                        commands: right_cmds,
                                        closed: false,
                                    };
                                    new_vdata.items.insert(idx + 1, right_item);
                                }
                                (true, false) => {
                                    new_vdata.items[idx].geometry = VectorGeometry::Path {
                                        commands: left_cmds,
                                        closed: false,
                                    };
                                }
                                (false, true) => {
                                    new_vdata.items[idx].geometry = VectorGeometry::Path {
                                        commands: right_cmds,
                                        closed: false,
                                    };
                                }
                                (false, false) => {
                                    new_vdata.items.remove(idx);
                                }
                            }
                            changed = true;
                        }
                    } else {
                        return Err((
                            "non_adjacent_nodes",
                            "select 2 adjacent nodes to delete the segment between them".to_owned(),
                        ));
                    }
                }
            }
        }
        PathNodeOp::Delete
        | PathNodeOp::AddMidpoint
        | PathNodeOp::ToCorner
        | PathNodeOp::ToSmooth
        | PathNodeOp::RoundCorner { .. } => {
            let mut by_item: std::collections::BTreeMap<VectorItemId, Vec<usize>> =
                std::collections::BTreeMap::new();
            for n in &layer_nodes {
                by_item.entry(n.item_id).or_default().push(n.cmd_idx);
            }
            for idxs in by_item.values_mut() {
                idxs.sort_unstable();
                idxs.dedup();
            }

            let mut remove_items = Vec::new();
            for (item_id, sel_cis) in by_item {
                let Some(idx) = new_vdata.items.iter().position(|it| it.id == item_id) else {
                    continue;
                };
                let (mut cmds, mut closed) =
                    geometry_to_bezier_path(&new_vdata.items[idx].geometry);
                let had_close = matches!(cmds.last(), Some(VectorPathCommand::Close));
                if had_close {
                    cmds.pop();
                }

                match node_op {
                    PathNodeOp::Delete => {
                        let mut surviving = Vec::with_capacity(cmds.len());
                        for (i, c) in cmds.into_iter().enumerate() {
                            if !sel_cis.contains(&i) {
                                surviving.push(c);
                            }
                        }
                        if surviving.len() < 2 {
                            remove_items.push(item_id);
                            changed = true;
                            continue;
                        }
                        if let Some(p0) = cmd_anchor_pt(&surviving[0]) {
                            surviving[0] = VectorPathCommand::MoveTo { x: p0[0], y: p0[1] };
                        }
                        if surviving.len() < 3 {
                            closed = false;
                        }
                        cmds = surviving;
                        changed = true;
                    }
                    PathNodeOp::AddMidpoint => {
                        let anchors = anchor_cmd_indices(&cmds);
                        for &ci in sel_cis.iter().rev() {
                            let Some(ap) = anchors.iter().position(|&a| a == ci) else {
                                continue;
                            };
                            let Some(p0) = cmd_anchor_pt(&cmds[ci]) else {
                                continue;
                            };
                            if ap + 1 < anchors.len() {
                                let next_ci = anchors[ap + 1];
                                match cmds[next_ci] {
                                    VectorPathCommand::LineTo { x, y } => {
                                        cmds.insert(
                                            next_ci,
                                            VectorPathCommand::LineTo {
                                                x: (p0[0] + x) * 0.5,
                                                y: (p0[1] + y) * 0.5,
                                            },
                                        );
                                        changed = true;
                                    }
                                    VectorPathCommand::CubicTo {
                                        cx1,
                                        cy1,
                                        cx2,
                                        cy2,
                                        x,
                                        y,
                                    } => {
                                        let m01 = [(p0[0] + cx1) * 0.5, (p0[1] + cy1) * 0.5];
                                        let m12 = [(cx1 + cx2) * 0.5, (cy1 + cy2) * 0.5];
                                        let m23 = [(cx2 + x) * 0.5, (cy2 + y) * 0.5];
                                        let q0 = [(m01[0] + m12[0]) * 0.5, (m01[1] + m12[1]) * 0.5];
                                        let q1 = [(m12[0] + m23[0]) * 0.5, (m12[1] + m23[1]) * 0.5];
                                        let mid = [(q0[0] + q1[0]) * 0.5, (q0[1] + q1[1]) * 0.5];
                                        cmds[next_ci] = VectorPathCommand::CubicTo {
                                            cx1: q1[0],
                                            cy1: q1[1],
                                            cx2: m23[0],
                                            cy2: m23[1],
                                            x,
                                            y,
                                        };
                                        cmds.insert(
                                            next_ci,
                                            VectorPathCommand::CubicTo {
                                                cx1: m01[0],
                                                cy1: m01[1],
                                                cx2: q0[0],
                                                cy2: q0[1],
                                                x: mid[0],
                                                y: mid[1],
                                            },
                                        );
                                        changed = true;
                                    }
                                    _ => {}
                                }
                            } else if closed && anchors.len() >= 2 {
                                let p1 = cmd_anchor_pt(&cmds[anchors[0]]).unwrap_or(p0);
                                cmds.push(VectorPathCommand::LineTo {
                                    x: (p0[0] + p1[0]) * 0.5,
                                    y: (p0[1] + p1[1]) * 0.5,
                                });
                                changed = true;
                            }
                        }
                    }
                    PathNodeOp::ToCorner => {
                        let anchors = anchor_cmd_indices(&cmds);
                        for &ci in &sel_cis {
                            let Some(ap) = anchors.iter().position(|&a| a == ci) else {
                                continue;
                            };
                            let Some(p) = cmd_anchor_pt(&cmds[ci]) else {
                                continue;
                            };
                            if let VectorPathCommand::CubicTo {
                                cx1,
                                cy1,
                                ref mut cx2,
                                ref mut cy2,
                                x,
                                y,
                            } = cmds[ci]
                            {
                                *cx2 = x;
                                *cy2 = y;
                                let prev_p = if ap > 0 {
                                    cmd_anchor_pt(&cmds[anchors[ap - 1]]).unwrap_or(p)
                                } else {
                                    p
                                };
                                if (cx1 - prev_p[0]).hypot(cy1 - prev_p[1]) < 0.5 {
                                    cmds[ci] = VectorPathCommand::LineTo { x, y };
                                }
                                changed = true;
                            }
                            if ap + 1 < anchors.len() {
                                let next_ci = anchors[ap + 1];
                                if let VectorPathCommand::CubicTo {
                                    ref mut cx1,
                                    ref mut cy1,
                                    cx2,
                                    cy2,
                                    x,
                                    y,
                                } = cmds[next_ci]
                                {
                                    *cx1 = p[0];
                                    *cy1 = p[1];
                                    if (cx2 - x).hypot(cy2 - y) < 0.5 {
                                        cmds[next_ci] = VectorPathCommand::LineTo { x, y };
                                    }
                                    changed = true;
                                }
                            }
                        }
                    }
                    PathNodeOp::ToSmooth => {
                        let anchors = anchor_cmd_indices(&cmds);
                        let n_anch = anchors.len();
                        if n_anch >= 3 {
                            for &ci in &sel_cis {
                                let Some(ap) = anchors.iter().position(|&a| a == ci) else {
                                    continue;
                                };
                                let prev_idx = if ap > 0 {
                                    Some(anchors[ap - 1])
                                } else if closed {
                                    Some(anchors[n_anch - 1])
                                } else {
                                    None
                                };
                                let next_idx = if ap + 1 < n_anch {
                                    Some(anchors[ap + 1])
                                } else if closed {
                                    Some(anchors[0])
                                } else {
                                    None
                                };
                                let (Some(pi), Some(ni)) = (prev_idx, next_idx) else {
                                    continue;
                                };
                                let p_prev = cmd_anchor_pt(&cmds[pi]).unwrap_or([0.0, 0.0]);
                                let p = cmd_anchor_pt(&cmds[ci]).unwrap_or([0.0, 0.0]);
                                let p_next = cmd_anchor_pt(&cmds[ni]).unwrap_or([0.0, 0.0]);
                                let mut tx = (p_next[0] - p_prev[0]) * 0.2;
                                let mut ty = (p_next[1] - p_prev[1]) * 0.2;
                                let d1 = (p[0] - p_prev[0]).hypot(p[1] - p_prev[1]);
                                let d2 = (p_next[0] - p[0]).hypot(p_next[1] - p[1]);
                                let t_len = tx.hypot(ty);
                                let max_len = 0.45 * d1.min(d2);
                                if t_len > max_len && t_len > 1e-4 {
                                    let s = max_len / t_len;
                                    tx *= s;
                                    ty *= s;
                                }
                                let h_in = [p[0] - tx, p[1] - ty];
                                let h_out = [p[0] + tx, p[1] + ty];

                                match cmds[ci] {
                                    VectorPathCommand::LineTo { x, y } => {
                                        cmds[ci] = VectorPathCommand::CubicTo {
                                            cx1: p_prev[0] + (p[0] - p_prev[0]) / 3.0,
                                            cy1: p_prev[1] + (p[1] - p_prev[1]) / 3.0,
                                            cx2: h_in[0],
                                            cy2: h_in[1],
                                            x,
                                            y,
                                        };
                                        changed = true;
                                    }
                                    VectorPathCommand::CubicTo {
                                        ref mut cx2,
                                        ref mut cy2,
                                        ..
                                    } => {
                                        *cx2 = h_in[0];
                                        *cy2 = h_in[1];
                                        changed = true;
                                    }
                                    _ => {}
                                }
                                match cmds[ni] {
                                    VectorPathCommand::LineTo { x, y } => {
                                        cmds[ni] = VectorPathCommand::CubicTo {
                                            cx1: h_out[0],
                                            cy1: h_out[1],
                                            cx2: p_next[0] - (p_next[0] - p[0]) / 3.0,
                                            cy2: p_next[1] - (p_next[1] - p[1]) / 3.0,
                                            x,
                                            y,
                                        };
                                        changed = true;
                                    }
                                    VectorPathCommand::CubicTo {
                                        ref mut cx1,
                                        ref mut cy1,
                                        ..
                                    } => {
                                        *cx1 = h_out[0];
                                        *cy1 = h_out[1];
                                        changed = true;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    PathNodeOp::RoundCorner { radius_px } => {
                        let r_req = radius_px.max(0.5);
                        const KAPPA: f32 = 0.552_284_8;
                        for &ci in sel_cis.iter().rev() {
                            let anchors = anchor_cmd_indices(&cmds);
                            let n_anch = anchors.len();
                            if n_anch < 3 {
                                break;
                            }
                            let Some(ap) = anchors.iter().position(|&a| a == ci) else {
                                continue;
                            };
                            let prev_idx = if ap > 0 {
                                Some(anchors[ap - 1])
                            } else if closed {
                                Some(anchors[n_anch - 1])
                            } else {
                                None
                            };
                            let next_idx = if ap + 1 < n_anch {
                                Some(anchors[ap + 1])
                            } else if closed {
                                Some(anchors[0])
                            } else {
                                None
                            };
                            let (Some(pi), Some(ni)) = (prev_idx, next_idx) else {
                                continue;
                            };
                            let p_prev = cmd_anchor_pt(&cmds[pi]).unwrap_or([0.0, 0.0]);
                            let p = cmd_anchor_pt(&cmds[ci]).unwrap_or([0.0, 0.0]);
                            let p_next = cmd_anchor_pt(&cmds[ni]).unwrap_or([0.0, 0.0]);
                            let v1 = [p_prev[0] - p[0], p_prev[1] - p[1]];
                            let v2 = [p_next[0] - p[0], p_next[1] - p[1]];
                            let d1 = v1[0].hypot(v1[1]);
                            let d2 = v2[0].hypot(v2[1]);
                            if d1 < 1e-3 || d2 < 1e-3 {
                                continue;
                            }
                            let r = r_req.min(0.45 * d1.min(d2));
                            let p_start = [p[0] + v1[0] / d1 * r, p[1] + v1[1] / d1 * r];
                            let p_end = [p[0] + v2[0] / d2 * r, p[1] + v2[1] / d2 * r];
                            let c1 = [
                                p_start[0] + (p[0] - p_start[0]) * KAPPA,
                                p_start[1] + (p[1] - p_start[1]) * KAPPA,
                            ];
                            let c2 = [
                                p_end[0] + (p[0] - p_end[0]) * KAPPA,
                                p_end[1] + (p[1] - p_end[1]) * KAPPA,
                            ];
                            cmds[ci] = if ci == 0 {
                                VectorPathCommand::MoveTo {
                                    x: p_start[0],
                                    y: p_start[1],
                                }
                            } else {
                                VectorPathCommand::LineTo {
                                    x: p_start[0],
                                    y: p_start[1],
                                }
                            };
                            cmds.insert(
                                ci + 1,
                                VectorPathCommand::CubicTo {
                                    cx1: c1[0],
                                    cy1: c1[1],
                                    cx2: c2[0],
                                    cy2: c2[1],
                                    x: p_end[0],
                                    y: p_end[1],
                                },
                            );
                            changed = true;
                        }
                    }
                    PathNodeOp::DeleteSegment | PathNodeOp::Join | PathNodeOp::Break => {}
                }

                if closed {
                    cmds.push(VectorPathCommand::Close);
                }
                new_vdata.items[idx].geometry = VectorGeometry::Path {
                    commands: cmds,
                    closed,
                };
            }
            if !remove_items.is_empty() {
                new_vdata.items.retain(|it| !remove_items.contains(&it.id));
            }
        }
    }

    if !changed {
        return Ok(());
    }

    new_vdata.rebuild_cache();
    let old_ox = doc.layers[pos].meta.offset_x;
    let old_oy = doc.layers[pos].meta.offset_y;
    let label = match node_op {
        PathNodeOp::Delete => "Delete Path Node",
        PathNodeOp::DeleteSegment => "Delete Path Segment",
        PathNodeOp::AddMidpoint => "Add Path Node",
        PathNodeOp::ToCorner => "Convert Node to Corner",
        PathNodeOp::ToSmooth => "Convert Node to Smooth",
        PathNodeOp::RoundCorner { .. } => "Round Path Corner",
        PathNodeOp::Join => "Join Path Nodes",
        PathNodeOp::Break => "Break Path at Node",
    };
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
    doc.push_history(HistoryRecord::new(label, hist_op, None));
    Ok(())
}
