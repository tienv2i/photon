//! Vector Layer data model and pure-Rust deterministic tile-based rasterizer.
//!
//! Zero GUI / GPU dependencies so `editor-gui` and `editor-headless` produce bit-identical
//! Straight RGBA8 output (`0` replay divergences).

use std::collections::HashMap;

use editor_protocol::{
    IDENTITY_AFFINE_2D, VectorFillRule, VectorGeometry, VectorItem, VectorItemId,
    VectorItemSummary, VectorLineCap, VectorLineJoin, VectorPathCommand, VectorStrokeAlign,
    VectorStrokeStyle,
};
use serde::{Deserialize, Serialize};

use crate::blend::blend_normal_straight_fast;
use crate::selection::{SelectionMask, SelectionReader};
use crate::tile::{CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord, TiledSurface};

/// Maximum flattening error (in pixels) for adaptive De Casteljau cubic Bézier subdivision.
const BEZIER_FLATNESS_PX: f64 = 0.15;
const MAX_BEZIER_DEPTH: u8 = 10;
/// Cubic Bézier magic constant for quarter-circle approximation: `4/3 * (sqrt(2) - 1)`.
const KAPPA: f64 = 0.5522847498307936;
/// Vertical supersampling sub-scanlines per pixel row for analytic fill coverage.
const FILL_SUBSAMPLES: usize = 4;
/// Guard clamp on rasterized bounding boxes to avoid OOM on pathological coordinates.
const MAX_RASTER_COORD: i32 = 32_768;

/// Serializable payload persisted inside `.ora` (`data/vector_<id>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorLayerSerialized {
    pub items: Vec<VectorItem>,
    pub next_item_id: u64,
}

/// Authoritative Vector Layer state with a lazy/rebuilt `TiledSurface` cache.
#[derive(Debug, Clone)]
pub struct VectorLayerData {
    pub items: Vec<VectorItem>,
    pub next_item_id: u64,
    pub revision: u64,
    pub cached_surface: TiledSurface,
    pub cached_revision: u64,
}

impl Default for VectorLayerData {
    fn default() -> Self {
        Self::new()
    }
}

impl VectorLayerData {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_item_id: 1,
            revision: 1,
            cached_surface: TiledSurface::new(),
            cached_revision: 1,
        }
    }

    pub fn from_items(mut items: Vec<VectorItem>) -> Self {
        let mut max_id = 0u64;
        for item in &items {
            max_id = max_id.max(item.id.0);
        }
        let mut next_id = max_id.saturating_add(1).max(1);
        for item in &mut items {
            if item.id.0 == 0 {
                item.id = VectorItemId(next_id);
                next_id = next_id.saturating_add(1);
            }
        }
        let mut data = Self {
            items,
            next_item_id: next_id,
            revision: 1,
            cached_surface: TiledSurface::new(),
            cached_revision: 0,
        };
        data.rebuild_cache();
        data
    }

    pub fn allocate_item_id(&mut self) -> VectorItemId {
        let id = VectorItemId(self.next_item_id);
        self.next_item_id = self.next_item_id.saturating_add(1);
        id
    }

    pub fn add_item(&mut self, mut item: VectorItem) -> VectorItemId {
        if item.id.0 == 0 || self.items.iter().any(|existing| existing.id == item.id) {
            item.id = self.allocate_item_id();
        } else {
            self.next_item_id = self.next_item_id.max(item.id.0.saturating_add(1));
        }
        if item
            .name
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
        {
            item.name = Some(auto_vector_item_name(&self.items, &item.geometry));
        }
        let id = item.id;
        self.items.push(item);
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
        id
    }

    pub fn item_summaries(&self) -> Vec<VectorItemSummary> {
        self.items
            .iter()
            .map(|item| VectorItemSummary {
                id: item.id,
                name: item
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| auto_vector_item_name(&[], &item.geometry)),
                kind: vector_item_kind_label(&item.geometry).to_owned(),
                visible: item.visible,
                locked: item.locked,
            })
            .collect()
    }

    pub fn rename_item(&mut self, item_id: VectorItemId, name: &str) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == item_id) else {
            return false;
        };
        let name = name.trim();
        item.name = if name.is_empty() {
            None
        } else {
            Some(name.to_owned())
        };
        self.revision = self.revision.saturating_add(1);
        true
    }

    pub fn set_item_visible(&mut self, item_id: VectorItemId, visible: bool) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == item_id) else {
            return false;
        };
        if item.visible == visible {
            return true;
        }
        item.visible = visible;
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
        true
    }

    pub fn set_item_locked(&mut self, item_id: VectorItemId, locked: bool) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == item_id) else {
            return false;
        };
        item.locked = locked;
        self.revision = self.revision.saturating_add(1);
        true
    }

    pub fn reorder_item(&mut self, item_id: VectorItemId, new_index: usize) -> bool {
        let Some(old_index) = self.items.iter().position(|item| item.id == item_id) else {
            return false;
        };
        let new_index = new_index.min(self.items.len().saturating_sub(1));
        if old_index == new_index {
            return true;
        }
        let item = self.items.remove(old_index);
        self.items.insert(new_index, item);
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
        true
    }

    pub fn update_item(&mut self, item: VectorItem) -> bool {
        let Some(slot) = self
            .items
            .iter_mut()
            .find(|existing| existing.id == item.id)
        else {
            return false;
        };
        *slot = item;
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
        true
    }

    pub fn remove_item(&mut self, item_id: VectorItemId) -> Option<VectorItem> {
        let pos = self.items.iter().position(|it| it.id == item_id)?;
        let removed = self.items.remove(pos);
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
        Some(removed)
    }

    /// Composes a 2D affine matrix `m = [a, b, c, d, tx, ty]` in front of every item's
    /// local transform (`M_new = m * item.transform`) and re-rasterizes from vector geometry.
    pub fn apply_affine(&mut self, m: [f64; 6]) {
        for item in &mut self.items {
            item.transform = mul_affine_2d(m, item.transform);
        }
        self.revision = self.revision.saturating_add(1);
        self.rebuild_cache();
    }

    /// Re-rasterizes all vector items into `self.cached_surface`.
    pub fn rebuild_cache(&mut self) {
        let mut surface = TiledSurface::new();
        let mut all_touched = Vec::new();
        for item in &self.items {
            if item.visible {
                all_touched.extend(rasterize_vector_item_onto(&mut surface, item, None, 0, 0));
            }
        }
        surface.trim_transparent_tiles(all_touched);
        self.cached_surface = surface;
        self.cached_revision = self.revision;
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        let payload = VectorLayerSerialized {
            items: self.items.clone(),
            next_item_id: self.next_item_id,
        };
        serde_json::to_vec(&payload)
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let payload: VectorLayerSerialized = serde_json::from_slice(bytes)?;
        let mut data = Self::from_items(payload.items);
        data.next_item_id = data.next_item_id.max(payload.next_item_id);
        Ok(data)
    }
}

pub fn vector_item_kind_label(geometry: &VectorGeometry) -> &'static str {
    match geometry {
        VectorGeometry::Rect { .. } => "Rectangle",
        VectorGeometry::Ellipse { .. } => "Ellipse",
        VectorGeometry::Polygon { star: true, .. } => "Star",
        VectorGeometry::Polygon { star: false, .. } => "Polygon",
        VectorGeometry::Line { .. } => "Line",
        VectorGeometry::Path { .. } => "Path",
    }
}

fn auto_vector_item_name(items: &[VectorItem], geometry: &VectorGeometry) -> String {
    let base = vector_item_kind_label(geometry);
    let mut n = 1usize;
    loop {
        let candidate = format!("{base} {n}");
        if !items
            .iter()
            .any(|item| item.name.as_deref() == Some(candidate.as_str()))
        {
            return candidate;
        }
        n += 1;
    }
}

/// Multiplies two 2D affine matrices `lhs * rhs` where `[a, b, c, d, tx, ty]` maps
/// `(x, y) -> (a*x + c*y + tx, b*x + d*y + ty)`.
#[inline]
pub fn mul_affine_2d(lhs: [f64; 6], rhs: [f64; 6]) -> [f64; 6] {
    let [la, lb, lc, ld, ltx, lty] = lhs;
    let [ra, rb, rc, rd, rtx, rty] = rhs;
    [
        la * ra + lc * rb,
        lb * ra + ld * rb,
        la * rc + lc * rd,
        lb * rc + ld * rd,
        la * rtx + lc * rty + ltx,
        lb * rtx + ld * rty + lty,
    ]
}

#[inline]
pub fn apply_affine_point(m: [f64; 6], p: [f64; 2]) -> [f64; 2] {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}

#[derive(Debug, Clone)]
pub struct FlattenedSubpath {
    pub points: Vec<[f64; 2]>,
    pub closed: bool,
}

/// Flattens a cubic Bézier curve `(p0, p1, p2, p3)` into `out` using adaptive De Casteljau
/// subdivision within `BEZIER_FLATNESS_PX` pixel tolerance.
fn flatten_cubic_recursive(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    depth: u8,
    out: &mut Vec<[f64; 2]>,
) {
    // Distance from control points p1, p2 to chord p0->p3
    let dx = p3[0] - p0[0];
    let dy = p3[1] - p0[1];
    let d1 = ((p1[0] - p3[0]) * dy - (p1[1] - p3[1]) * dx).abs();
    let d2 = ((p2[0] - p3[0]) * dy - (p2[1] - p3[1]) * dx).abs();
    let chord_len_sq = dx * dx + dy * dy;
    let flat_enough = if chord_len_sq <= 1e-9 {
        let e1 = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
        let e2 = (p2[0] - p0[0]).hypot(p2[1] - p0[1]);
        e1.max(e2) <= BEZIER_FLATNESS_PX
    } else {
        let sum = d1 + d2;
        sum * sum <= (BEZIER_FLATNESS_PX * BEZIER_FLATNESS_PX) * chord_len_sq
    };

    if flat_enough || depth >= MAX_BEZIER_DEPTH {
        out.push(p3);
        return;
    }

    let p01 = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
    let p12 = [(p1[0] + p2[0]) * 0.5, (p1[1] + p2[1]) * 0.5];
    let p23 = [(p2[0] + p3[0]) * 0.5, (p2[1] + p3[1]) * 0.5];
    let p012 = [(p01[0] + p12[0]) * 0.5, (p01[1] + p12[1]) * 0.5];
    let p123 = [(p12[0] + p23[0]) * 0.5, (p12[1] + p23[1]) * 0.5];
    let mid = [(p012[0] + p123[0]) * 0.5, (p012[1] + p123[1]) * 0.5];

    flatten_cubic_recursive(p0, p01, p012, mid, depth + 1, out);
    flatten_cubic_recursive(mid, p123, p23, p3, depth + 1, out);
}

/// Flattens [`VectorPathCommand`] slice into polylines in local coordinates.
pub fn flatten_path_commands(
    commands: &[VectorPathCommand],
    default_closed: bool,
) -> Vec<FlattenedSubpath> {
    let mut subpaths: Vec<FlattenedSubpath> = Vec::new();
    let mut cur_points: Vec<[f64; 2]> = Vec::new();
    let mut cur_closed = false;

    let flush = |pts: &mut Vec<[f64; 2]>, closed: &mut bool, out: &mut Vec<FlattenedSubpath>| {
        if !pts.is_empty() {
            out.push(FlattenedSubpath {
                points: std::mem::take(pts),
                closed: *closed || default_closed,
            });
            *closed = false;
        }
    };

    for &cmd in commands {
        match cmd {
            VectorPathCommand::MoveTo { x, y } => {
                flush(&mut cur_points, &mut cur_closed, &mut subpaths);
                cur_points.push([f64::from(x), f64::from(y)]);
            }
            VectorPathCommand::LineTo { x, y } => {
                cur_points.push([f64::from(x), f64::from(y)]);
            }
            VectorPathCommand::CubicTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } => {
                let p0 = cur_points
                    .last()
                    .copied()
                    .unwrap_or([f64::from(cx1), f64::from(cy1)]);
                if cur_points.is_empty() {
                    cur_points.push(p0);
                }
                flatten_cubic_recursive(
                    p0,
                    [f64::from(cx1), f64::from(cy1)],
                    [f64::from(cx2), f64::from(cy2)],
                    [f64::from(x), f64::from(y)],
                    0,
                    &mut cur_points,
                );
            }
            VectorPathCommand::Close => {
                cur_closed = true;
                flush(&mut cur_points, &mut cur_closed, &mut subpaths);
            }
        }
    }
    flush(&mut cur_points, &mut cur_closed, &mut subpaths);
    subpaths
}

/// Converts any [`VectorGeometry`] + `transform` into flattened subpaths in layer space.
pub fn geometry_to_subpaths(
    geometry: &VectorGeometry,
    transform: [f64; 6],
    stroke_width_hint: f32,
) -> Vec<FlattenedSubpath> {
    let mut raw: Vec<FlattenedSubpath> = match geometry {
        VectorGeometry::Rect {
            x,
            y,
            width,
            height,
            corner_radius,
        } => {
            let (rx0, rw) = if *width >= 0.0 {
                (f64::from(*x), f64::from(*width))
            } else {
                (f64::from(*x + *width), f64::from(-*width))
            };
            let (ry0, rh) = if *height >= 0.0 {
                (f64::from(*y), f64::from(*height))
            } else {
                (f64::from(*y + *height), f64::from(-*height))
            };
            if rw <= 1e-4 || rh <= 1e-4 {
                Vec::new()
            } else {
                let r = f64::from(corner_radius.max(0.0))
                    .min(rw * 0.5)
                    .min(rh * 0.5);
                if r <= 0.01 {
                    vec![FlattenedSubpath {
                        points: vec![
                            [rx0, ry0],
                            [rx0 + rw, ry0],
                            [rx0 + rw, ry0 + rh],
                            [rx0, ry0 + rh],
                        ],
                        closed: true,
                    }]
                } else {
                    let k = r * KAPPA;
                    let x1 = rx0 + rw;
                    let y1 = ry0 + rh;
                    let cmds = vec![
                        VectorPathCommand::MoveTo {
                            x: (rx0 + r) as f32,
                            y: ry0 as f32,
                        },
                        VectorPathCommand::LineTo {
                            x: (x1 - r) as f32,
                            y: ry0 as f32,
                        },
                        VectorPathCommand::CubicTo {
                            cx1: (x1 - r + k) as f32,
                            cy1: ry0 as f32,
                            cx2: x1 as f32,
                            cy2: (ry0 + r - k) as f32,
                            x: x1 as f32,
                            y: (ry0 + r) as f32,
                        },
                        VectorPathCommand::LineTo {
                            x: x1 as f32,
                            y: (y1 - r) as f32,
                        },
                        VectorPathCommand::CubicTo {
                            cx1: x1 as f32,
                            cy1: (y1 - r + k) as f32,
                            cx2: (x1 - r + k) as f32,
                            cy2: y1 as f32,
                            x: (x1 - r) as f32,
                            y: y1 as f32,
                        },
                        VectorPathCommand::LineTo {
                            x: (rx0 + r) as f32,
                            y: y1 as f32,
                        },
                        VectorPathCommand::CubicTo {
                            cx1: (rx0 + r - k) as f32,
                            cy1: y1 as f32,
                            cx2: rx0 as f32,
                            cy2: (y1 - r + k) as f32,
                            x: rx0 as f32,
                            y: (y1 - r) as f32,
                        },
                        VectorPathCommand::LineTo {
                            x: rx0 as f32,
                            y: (ry0 + r) as f32,
                        },
                        VectorPathCommand::CubicTo {
                            cx1: rx0 as f32,
                            cy1: (ry0 + r - k) as f32,
                            cx2: (rx0 + r - k) as f32,
                            cy2: ry0 as f32,
                            x: (rx0 + r) as f32,
                            y: ry0 as f32,
                        },
                        VectorPathCommand::Close,
                    ];
                    flatten_path_commands(&cmds, true)
                }
            }
        }
        VectorGeometry::Ellipse { cx, cy, rx, ry } => {
            let rx = f64::from(rx.abs());
            let ry = f64::from(ry.abs());
            if rx <= 1e-4 || ry <= 1e-4 {
                Vec::new()
            } else {
                let cx = f64::from(*cx);
                let cy = f64::from(*cy);
                let kx = rx * KAPPA;
                let ky = ry * KAPPA;
                let cmds = vec![
                    VectorPathCommand::MoveTo {
                        x: (cx + rx) as f32,
                        y: cy as f32,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: (cx + rx) as f32,
                        cy1: (cy + ky) as f32,
                        cx2: (cx + kx) as f32,
                        cy2: (cy + ry) as f32,
                        x: cx as f32,
                        y: (cy + ry) as f32,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: (cx - kx) as f32,
                        cy1: (cy + ry) as f32,
                        cx2: (cx - rx) as f32,
                        cy2: (cy + ky) as f32,
                        x: (cx - rx) as f32,
                        y: cy as f32,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: (cx - rx) as f32,
                        cy1: (cy - ky) as f32,
                        cx2: (cx - kx) as f32,
                        cy2: (cy - ry) as f32,
                        x: cx as f32,
                        y: (cy - ry) as f32,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: (cx + kx) as f32,
                        cy1: (cy - ry) as f32,
                        cx2: (cx + rx) as f32,
                        cy2: (cy - ky) as f32,
                        x: (cx + rx) as f32,
                        y: cy as f32,
                    },
                    VectorPathCommand::Close,
                ];
                flatten_path_commands(&cmds, true)
            }
        }
        VectorGeometry::Polygon {
            cx,
            cy,
            radius,
            sides,
            star,
            inner_radius_ratio,
            rotation_deg,
        } => {
            let r = f64::from(radius.abs());
            let n = (*sides).clamp(3, 64) as usize;
            if r <= 1e-4 {
                Vec::new()
            } else {
                let cx = f64::from(*cx);
                let cy = f64::from(*cy);
                let base_angle = (-90.0 + f64::from(*rotation_deg)).to_radians();
                let mut pts = Vec::with_capacity(if *star { n * 2 } else { n });
                if *star {
                    let inner_r = r * f64::from(inner_radius_ratio.clamp(0.05, 0.99));
                    let total = n * 2;
                    for i in 0..total {
                        let a = base_angle + (i as f64) * std::f64::consts::TAU / (total as f64);
                        let rad = if i % 2 == 0 { r } else { inner_r };
                        pts.push([cx + rad * a.cos(), cy + rad * a.sin()]);
                    }
                } else {
                    for i in 0..n {
                        let a = base_angle + (i as f64) * std::f64::consts::TAU / (n as f64);
                        pts.push([cx + r * a.cos(), cy + r * a.sin()]);
                    }
                }
                vec![FlattenedSubpath {
                    points: pts,
                    closed: true,
                }]
            }
        }
        VectorGeometry::Line {
            x0,
            y0,
            x1,
            y1,
            arrow_start,
            arrow_end,
        } => {
            let p0 = [f64::from(*x0), f64::from(*y0)];
            let p1 = [f64::from(*x1), f64::from(*y1)];
            let mut list = vec![FlattenedSubpath {
                points: vec![p0, p1],
                closed: false,
            }];
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            let len = dx.hypot(dy);
            if len > 1e-4 {
                let ux = dx / len;
                let uy = dy / len;
                let nx = -uy;
                let ny = ux;
                let head_len = f64::from(stroke_width_hint.max(2.0) * 4.0).min(len * 0.45);
                let head_w = head_len * 0.45;
                if *arrow_end {
                    let base = [p1[0] - ux * head_len, p1[1] - uy * head_len];
                    list.push(FlattenedSubpath {
                        points: vec![
                            p1,
                            [base[0] + nx * head_w, base[1] + ny * head_w],
                            [base[0] - nx * head_w, base[1] - ny * head_w],
                        ],
                        closed: true,
                    });
                }
                if *arrow_start {
                    let base = [p0[0] + ux * head_len, p0[1] + uy * head_len];
                    list.push(FlattenedSubpath {
                        points: vec![
                            p0,
                            [base[0] + nx * head_w, base[1] + ny * head_w],
                            [base[0] - nx * head_w, base[1] - ny * head_w],
                        ],
                        closed: true,
                    });
                }
            }
            list
        }
        VectorGeometry::Path { commands, closed } => flatten_path_commands(commands, *closed),
    };

    if transform != IDENTITY_AFFINE_2D {
        for sp in &mut raw {
            for pt in &mut sp.points {
                *pt = apply_affine_point(transform, *pt);
            }
        }
    }
    raw
}

/// Samples evenly-spaced points along flattened path subpaths for `StrokePathWithBrush`.
pub fn sample_path_points_for_brush(
    commands: &[VectorPathCommand],
    closed: bool,
    step_px: f32,
) -> Vec<Vec<[f32; 2]>> {
    let subpaths = flatten_path_commands(commands, closed);
    let step = f64::from(step_px.max(0.5));
    let mut result = Vec::with_capacity(subpaths.len());
    for sp in subpaths {
        if sp.points.is_empty() {
            continue;
        }
        let mut pts: Vec<[f32; 2]> = Vec::new();
        pts.push([sp.points[0][0] as f32, sp.points[0][1] as f32]);
        let seg_count = if sp.closed {
            sp.points.len()
        } else {
            sp.points.len().saturating_sub(1)
        };
        for i in 0..seg_count {
            let a = sp.points[i];
            let b = sp.points[(i + 1) % sp.points.len()];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            let steps = (len / step).ceil().max(1.0) as usize;
            for s in 1..=steps {
                let t = (s as f64) / (steps as f64);
                pts.push([(a[0] + dx * t) as f32, (a[1] + dy * t) as f32]);
            }
        }
        result.push(pts);
    }
    result
}

/// Computes the axis-aligned integer bounding box `[x0, y0, x1_excl, y1_excl]` of subpaths,
/// expanded by `pad_px` pixels.
fn subpaths_bounds(subpaths: &[FlattenedSubpath], pad_px: f64) -> Option<[i32; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for sp in subpaths {
        for &[x, y] in &sp.points {
            if x.is_finite() && y.is_finite() {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !min_x.is_finite() {
        return None;
    }
    let x0 = ((min_x - pad_px).floor() as i32).clamp(-MAX_RASTER_COORD, MAX_RASTER_COORD);
    let y0 = ((min_y - pad_px).floor() as i32).clamp(-MAX_RASTER_COORD, MAX_RASTER_COORD);
    let x1 = ((max_x + pad_px).ceil() as i32).clamp(-MAX_RASTER_COORD, MAX_RASTER_COORD);
    let y1 = ((max_y + pad_px).ceil() as i32).clamp(-MAX_RASTER_COORD, MAX_RASTER_COORD);
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some([x0, y0, x1, y1])
    }
}

/// Splits a polyline into dashed segments when `dash_array` is non-empty.
fn apply_dash_pattern(sp: &FlattenedSubpath, dash_array: &[f32]) -> Vec<FlattenedSubpath> {
    let valid_dashes: Vec<f64> = dash_array
        .iter()
        .copied()
        .map(f64::from)
        .filter(|v| v.is_finite() && *v > 0.01)
        .collect();
    if valid_dashes.is_empty() || sp.points.len() < 2 {
        return vec![sp.clone()];
    }
    let pattern: Vec<f64> = if valid_dashes.len() % 2 == 1 {
        let mut doubled = valid_dashes.clone();
        doubled.extend_from_slice(&valid_dashes);
        doubled
    } else {
        valid_dashes
    };

    let mut out = Vec::new();
    let mut cur_dash: Vec<[f64; 2]> = Vec::new();
    let mut pat_idx = 0usize;
    let mut remaining = pattern[0];
    let mut draw_on = true;

    let seg_count = if sp.closed {
        sp.points.len()
    } else {
        sp.points.len() - 1
    };

    for i in 0..seg_count {
        let mut a = sp.points[i];
        let b = sp.points[(i + 1) % sp.points.len()];
        let mut seg_len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if seg_len <= 1e-6 {
            continue;
        }
        let ux = (b[0] - a[0]) / seg_len;
        let uy = (b[1] - a[1]) / seg_len;
        while seg_len > 1e-6 {
            let take = seg_len.min(remaining);
            let next = [a[0] + ux * take, a[1] + uy * take];
            if draw_on {
                if cur_dash.is_empty() {
                    cur_dash.push(a);
                }
                cur_dash.push(next);
            }
            a = next;
            seg_len -= take;
            remaining -= take;
            if remaining <= 1e-6 {
                if draw_on && cur_dash.len() >= 2 {
                    out.push(FlattenedSubpath {
                        points: std::mem::take(&mut cur_dash),
                        closed: false,
                    });
                }
                pat_idx = (pat_idx + 1) % pattern.len();
                remaining = pattern[pat_idx];
                draw_on = !draw_on;
            }
        }
    }
    if draw_on && cur_dash.len() >= 2 {
        out.push(FlattenedSubpath {
            points: cur_dash,
            closed: false,
        });
    }
    out
}

/// Computes analytic anti-aliased fill coverage `[0.0, 1.0]` for `subpaths` over `bounds`.
fn rasterize_fill_coverage(
    subpaths: &[FlattenedSubpath],
    fill_rule: VectorFillRule,
    bounds: [i32; 4],
) -> Vec<f32> {
    let w = (bounds[2] - bounds[0]) as usize;
    let h = (bounds[3] - bounds[1]) as usize;
    let mut cov = vec![0.0f32; w * h];

    // Collect directed edges (x0, y0, x1, y1, dir)
    let mut edges: Vec<(f64, f64, f64, f64, i32)> = Vec::new();
    for sp in subpaths {
        if sp.points.len() < 3 {
            continue;
        }
        let n = sp.points.len();
        for i in 0..n {
            let p0 = sp.points[i];
            let p1 = sp.points[(i + 1) % n];
            if (p0[1] - p1[1]).abs() <= 1e-9 {
                continue;
            }
            if p0[1] < p1[1] {
                edges.push((p0[0], p0[1], p1[0], p1[1], 1));
            } else {
                edges.push((p1[0], p1[1], p0[0], p0[1], -1));
            }
        }
    }
    if edges.is_empty() {
        return cov;
    }

    let sub_weight = 1.0f32 / (FILL_SUBSAMPLES as f32);
    let mut hits: Vec<(f64, i32)> = Vec::with_capacity(32);

    for row in 0..h {
        let py = f64::from(bounds[1] + row as i32);
        let row_offset = row * w;
        for s in 0..FILL_SUBSAMPLES {
            let sy = py + (s as f64 + 0.5) / (FILL_SUBSAMPLES as f64);
            hits.clear();
            for &(x0, y0, x1, y1, dir) in &edges {
                if sy >= y0 && sy < y1 {
                    let t = (sy - y0) / (y1 - y0);
                    hits.push((x0 + (x1 - x0) * t, dir));
                }
            }
            if hits.len() < 2 {
                continue;
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));

            let mut winding = 0i32;
            for pair in hits.windows(2) {
                winding += pair[0].1;
                let inside = match fill_rule {
                    VectorFillRule::NonZero => winding != 0,
                    VectorFillRule::EvenOdd => (winding & 1) != 0,
                };
                if !inside {
                    continue;
                }
                let xa = pair[0].0;
                let xb = pair[1].0;
                if xb <= xa {
                    continue;
                }
                let start_px = (xa.floor() as i32).max(bounds[0]);
                let end_px = (xb.ceil() as i32).min(bounds[2]);
                for px in start_px..end_px {
                    let left = f64::from(px);
                    let right = left + 1.0;
                    let overlap = (xb.min(right) - xa.max(left)).clamp(0.0, 1.0) as f32;
                    if overlap > 0.0 {
                        let col = (px - bounds[0]) as usize;
                        cov[row_offset + col] += overlap * sub_weight;
                    }
                }
            }
        }
    }

    cov
}

/// Computes anti-aliased stroke coverage `[0.0, 1.0]` for `subpaths` over `bounds`.
fn rasterize_stroke_coverage(
    subpaths: &[FlattenedSubpath],
    stroke: &VectorStrokeStyle,
    bounds: [i32; 4],
    fill_cov: Option<&[f32]>,
) -> Vec<f32> {
    let w = (bounds[2] - bounds[0]) as usize;
    let h = (bounds[3] - bounds[1]) as usize;
    let mut cov = vec![0.0f32; w * h];

    let effective_width = match stroke.align {
        VectorStrokeAlign::Center => f64::from(stroke.width_px.max(0.1)),
        VectorStrokeAlign::Inside | VectorStrokeAlign::Outside => {
            f64::from(stroke.width_px.max(0.1)) * 2.0
        }
    };
    let half_w = effective_width * 0.5;
    let aa_pad = half_w + 1.0;

    let mut stroked_paths = Vec::new();
    for sp in subpaths {
        stroked_paths.extend(apply_dash_pattern(sp, &stroke.dash_array));
    }

    for sp in &stroked_paths {
        if sp.points.len() < 2 {
            continue;
        }
        let seg_count = if sp.closed {
            sp.points.len()
        } else {
            sp.points.len() - 1
        };

        // 1. Segment bodies (with cap handling at open ends)
        for i in 0..seg_count {
            let a = sp.points[i];
            let b = sp.points[(i + 1) % sp.points.len()];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if len <= 1e-6 {
                continue;
            }
            let ux = dx / len;
            let uy = dy / len;

            let is_start_cap = !sp.closed && i == 0;
            let is_end_cap = !sp.closed && i + 1 == seg_count;

            let seg_min_x = (a[0].min(b[0]) - aa_pad).floor() as i32;
            let seg_max_x = (a[0].max(b[0]) + aa_pad).ceil() as i32;
            let seg_min_y = (a[1].min(b[1]) - aa_pad).floor() as i32;
            let seg_max_y = (a[1].max(b[1]) + aa_pad).ceil() as i32;

            let x0 = seg_min_x.max(bounds[0]);
            let x1 = seg_max_x.min(bounds[2]);
            let y0 = seg_min_y.max(bounds[1]);
            let y1 = seg_max_y.min(bounds[3]);

            for py in y0..y1 {
                let cy = f64::from(py) + 0.5;
                let row_off = ((py - bounds[1]) as usize) * w;
                for px in x0..x1 {
                    let cx = f64::from(px) + 0.5;
                    let rx = cx - a[0];
                    let ry = cy - a[1];
                    let along = rx * ux + ry * uy;
                    let perp = (rx * (-uy) + ry * ux).abs();

                    let dist = if along < 0.0 {
                        if is_start_cap {
                            match stroke.cap {
                                VectorLineCap::Butt => (-along).max(perp - half_w) + half_w,
                                VectorLineCap::Square => {
                                    (-along - half_w).max(perp - half_w) + half_w
                                }
                                VectorLineCap::Round => rx.hypot(ry),
                            }
                        } else {
                            // Join handled below; treat interior vertex as round join fallback
                            match stroke.join {
                                VectorLineJoin::Round => rx.hypot(ry),
                                VectorLineJoin::Bevel | VectorLineJoin::Miter => {
                                    (-along).max(perp - half_w) + half_w
                                }
                            }
                        }
                    } else if along > len {
                        let ex = cx - b[0];
                        let ey = cy - b[1];
                        let over = along - len;
                        if is_end_cap {
                            match stroke.cap {
                                VectorLineCap::Butt => over.max(perp - half_w) + half_w,
                                VectorLineCap::Square => {
                                    (over - half_w).max(perp - half_w) + half_w
                                }
                                VectorLineCap::Round => ex.hypot(ey),
                            }
                        } else {
                            match stroke.join {
                                VectorLineJoin::Round => ex.hypot(ey),
                                VectorLineJoin::Bevel | VectorLineJoin::Miter => {
                                    over.max(perp - half_w) + half_w
                                }
                            }
                        }
                    } else {
                        perp
                    };

                    let c = (half_w + 0.5 - dist).clamp(0.0, 1.0) as f32;
                    if c > 0.0 {
                        let idx = row_off + (px - bounds[0]) as usize;
                        if c > cov[idx] {
                            cov[idx] = c;
                        }
                    }
                }
            }
        }

        // 2. Round vertex joints for interior vertices when join == Round
        if matches!(stroke.join, VectorLineJoin::Round) {
            let start_v = if sp.closed { 0 } else { 1 };
            let end_v = if sp.closed {
                sp.points.len()
            } else {
                sp.points.len().saturating_sub(1)
            };
            for &p in sp.points.iter().take(end_v).skip(start_v) {
                let x0 = ((p[0] - aa_pad).floor() as i32).max(bounds[0]);
                let x1 = ((p[0] + aa_pad).ceil() as i32).min(bounds[2]);
                let y0 = ((p[1] - aa_pad).floor() as i32).max(bounds[1]);
                let y1 = ((p[1] + aa_pad).ceil() as i32).min(bounds[3]);
                for py in y0..y1 {
                    let cy = f64::from(py) + 0.5;
                    let row_off = ((py - bounds[1]) as usize) * w;
                    for px in x0..x1 {
                        let cx = f64::from(px) + 0.5;
                        let d = (cx - p[0]).hypot(cy - p[1]);
                        let c = (half_w + 0.5 - d).clamp(0.0, 1.0) as f32;
                        if c > 0.0 {
                            let idx = row_off + (px - bounds[0]) as usize;
                            if c > cov[idx] {
                                cov[idx] = c;
                            }
                        }
                    }
                }
            }
        }
    }

    // Apply Inside / Outside alignment using fill coverage
    if let Some(fcov) = fill_cov {
        match stroke.align {
            VectorStrokeAlign::Center => {}
            VectorStrokeAlign::Inside => {
                for (sc, &fc) in cov.iter_mut().zip(fcov.iter()) {
                    *sc *= fc;
                }
            }
            VectorStrokeAlign::Outside => {
                for (sc, &fc) in cov.iter_mut().zip(fcov.iter()) {
                    *sc *= 1.0 - fc;
                }
            }
        }
    }

    cov
}

/// Blends a coverage map with Straight RGBA8 `rgba` onto `surface` (in layer-local coordinates),
/// optionally masked by `selection` (in canvas coordinates with layer offset `(offset_x, offset_y)`).
fn composite_coverage_onto_surface(
    surface: &mut TiledSurface,
    bounds: [i32; 4],
    cov: &[f32],
    rgba: [u8; 4],
    selection: Option<&SelectionMask>,
    layer_offset_x: i32,
    layer_offset_y: i32,
) {
    if rgba[3] == 0 {
        return;
    }
    let w = (bounds[2] - bounds[0]) as usize;
    let base_alpha = f32::from(rgba[3]) / 255.0;

    // Group writes by 256x256 tile for cache-friendly CoW mutation
    let tx0 = bounds[0].div_euclid(CPU_TILE_SIZE as i32);
    let ty0 = bounds[1].div_euclid(CPU_TILE_SIZE as i32);
    let tx1 = (bounds[2] - 1).div_euclid(CPU_TILE_SIZE as i32);
    let ty1 = (bounds[3] - 1).div_euclid(CPU_TILE_SIZE as i32);

    let mut sel_reader = selection.map(SelectionReader::new);

    for ty in ty0..=ty1 {
        let tile_y0 = (i64::from(ty) * CPU_TILE_SIZE_I64) as i32;
        let y_start = bounds[1].max(tile_y0);
        let y_end = bounds[3].min(tile_y0 + CPU_TILE_SIZE as i32);
        for tx in tx0..=tx1 {
            let tile_x0 = (i64::from(tx) * CPU_TILE_SIZE_I64) as i32;
            let x_start = bounds[0].max(tile_x0);
            let x_end = bounds[2].min(tile_x0 + CPU_TILE_SIZE as i32);

            // Quick check if any pixel in this tile has non-zero coverage
            let mut any_cov = false;
            'scan: for py in y_start..y_end {
                let row_off = ((py - bounds[1]) as usize) * w;
                for px in x_start..x_end {
                    if cov[row_off + (px - bounds[0]) as usize] > 1e-4 {
                        any_cov = true;
                        break 'scan;
                    }
                }
            }
            if !any_cov {
                continue;
            }

            let tile_buf = surface.get_or_create_tile_mut(TileCoord::new(tx, ty));
            for py in y_start..y_end {
                let row_off = ((py - bounds[1]) as usize) * w;
                let ly = (py - tile_y0) as usize;
                let tile_row = ly * (CPU_TILE_SIZE as usize);
                for px in x_start..x_end {
                    let c = cov[row_off + (px - bounds[0]) as usize];
                    if c <= 1e-4 {
                        continue;
                    }
                    let sel_a = match &mut sel_reader {
                        Some(sr) => {
                            let a = sr.get(px + layer_offset_x, py + layer_offset_y);
                            if a == 0 {
                                continue;
                            }
                            f32::from(a) / 255.0
                        }
                        None => 1.0,
                    };
                    let sa = (c * base_alpha * sel_a).clamp(0.0, 1.0);
                    if sa <= 1e-5 {
                        continue;
                    }
                    let lx = (px - tile_x0) as usize;
                    let off = (tile_row + lx) * 4;
                    let dst: &mut [u8; 4] = (&mut tile_buf[off..off + 4]).try_into().unwrap();
                    if dst[3] == 0 {
                        *dst = [
                            rgba[0],
                            rgba[1],
                            rgba[2],
                            (sa * 255.0).round().clamp(0.0, 255.0) as u8,
                        ];
                    } else {
                        blend_normal_straight_fast(dst, rgba, sa);
                    }
                }
            }
        }
    }
}

/// Rasterizes a single [`VectorItem`] onto `surface` (in layer-local coordinates).
/// Returns the touched `TileCoord`s.
pub fn rasterize_vector_item_onto(
    surface: &mut TiledSurface,
    item: &VectorItem,
    selection: Option<&SelectionMask>,
    layer_offset_x: i32,
    layer_offset_y: i32,
) -> Vec<TileCoord> {
    let stroke_w = item.stroke.as_ref().map(|s| s.width_px).unwrap_or(0.0);
    let subpaths = geometry_to_subpaths(&item.geometry, item.transform, stroke_w);
    if subpaths.is_empty() {
        return Vec::new();
    }

    let pad = f64::from(stroke_w) + 2.0;
    let Some(bounds) = subpaths_bounds(&subpaths, pad) else {
        return Vec::new();
    };

    let need_fill_cov = item.fill_rgba.is_some()
        || item
            .stroke
            .as_ref()
            .is_some_and(|s| s.align != VectorStrokeAlign::Center);

    let fill_cov = if need_fill_cov {
        Some(rasterize_fill_coverage(&subpaths, item.fill_rule, bounds))
    } else {
        None
    };

    if let (Some(fill_rgba), Some(fcov)) = (item.fill_rgba, fill_cov.as_deref()) {
        composite_coverage_onto_surface(
            surface,
            bounds,
            fcov,
            fill_rgba,
            selection,
            layer_offset_x,
            layer_offset_y,
        );
    }

    if let Some(stroke) = &item.stroke
        && stroke.rgba[3] > 0
        && stroke.width_px > 0.05
    {
        let scov = rasterize_stroke_coverage(&subpaths, stroke, bounds, fill_cov.as_deref());
        composite_coverage_onto_surface(
            surface,
            bounds,
            &scov,
            stroke.rgba,
            selection,
            layer_offset_x,
            layer_offset_y,
        );
    }

    // Return tile coordinates overlapping `bounds`
    let tx0 = bounds[0].div_euclid(CPU_TILE_SIZE as i32);
    let ty0 = bounds[1].div_euclid(CPU_TILE_SIZE as i32);
    let tx1 = (bounds[2] - 1).div_euclid(CPU_TILE_SIZE as i32);
    let ty1 = (bounds[3] - 1).div_euclid(CPU_TILE_SIZE as i32);
    let mut touched = Vec::with_capacity(((tx1 - tx0 + 1) * (ty1 - ty0 + 1)) as usize);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            touched.push(TileCoord::new(tx, ty));
        }
    }
    touched
}

/// Computes the bounding box of a single [`VectorItem`] in layer-local coordinates.
pub fn vector_item_bounds(item: &VectorItem) -> Option<[f32; 4]> {
    let stroke_w = item.stroke.as_ref().map(|s| s.width_px).unwrap_or(0.0);
    let subpaths = geometry_to_subpaths(&item.geometry, item.transform, stroke_w);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for sp in &subpaths {
        for &[x, y] in &sp.points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if min_x.is_finite() {
        Some([min_x as f32, min_y as f32, max_x as f32, max_y as f32])
    } else {
        None
    }
}

/// Captures tile deltas for rasterizing a [`VectorItem`] directly onto a Paint Layer.
pub fn capture_rasterize_shape_delta(
    surface: &mut TiledSurface,
    item: &VectorItem,
    selection: Option<&SelectionMask>,
    layer_offset_x: i32,
    layer_offset_y: i32,
) -> Vec<(
    TileCoord,
    Option<crate::tile::TileEntry>,
    Option<crate::tile::TileEntry>,
)> {
    let stroke_w = item.stroke.as_ref().map(|s| s.width_px).unwrap_or(0.0);
    let subpaths = geometry_to_subpaths(&item.geometry, item.transform, stroke_w);
    let Some(bounds) = subpaths_bounds(&subpaths, f64::from(stroke_w) + 2.0) else {
        return Vec::new();
    };
    let tx0 = bounds[0].div_euclid(CPU_TILE_SIZE as i32);
    let ty0 = bounds[1].div_euclid(CPU_TILE_SIZE as i32);
    let tx1 = (bounds[2] - 1).div_euclid(CPU_TILE_SIZE as i32);
    let ty1 = (bounds[3] - 1).div_euclid(CPU_TILE_SIZE as i32);

    let mut before_map: HashMap<TileCoord, Option<crate::tile::TileEntry>> = HashMap::new();
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let coord = TileCoord::new(tx, ty);
            before_map.insert(coord, surface.get_tile(coord).cloned());
        }
    }

    let touched =
        rasterize_vector_item_onto(surface, item, selection, layer_offset_x, layer_offset_y);
    surface.trim_transparent_tiles(touched.iter().copied());

    let mut deltas = Vec::new();
    for coord in touched {
        let before = before_map.remove(&coord).flatten();
        let after = surface.get_tile(coord).cloned();
        let changed = match (&before, &after) {
            (None, None) => false,
            (Some(a), Some(b)) => !std::sync::Arc::ptr_eq(&a.data, &b.data) && a.data != b.data,
            _ => true,
        };
        if changed {
            deltas.push((coord, before, after));
        }
    }
    deltas
}

/// Converts any parametric [`VectorGeometry`] (`Rect`, `Ellipse`, `Polygon`/`Star`, `Line`)
/// into an exact Cubic Bézier [`VectorGeometry::Path`] command list for node-level editing.
/// The final segment can explicitly return to the first anchor before Close.
pub fn closing_anchor_alias(commands: &[VectorPathCommand]) -> Option<usize> {
    let (VectorPathCommand::Close, segments) = commands.split_last()? else {
        return None;
    };
    let [VectorPathCommand::MoveTo { x, y }, rest @ ..] = segments else {
        return None;
    };
    if rest.iter().any(|cmd| {
        matches!(
            cmd,
            VectorPathCommand::MoveTo { .. } | VectorPathCommand::Close
        )
    }) {
        return None;
    }
    match rest.last()? {
        VectorPathCommand::CubicTo {
            x: end_x, y: end_y, ..
        }
        | VectorPathCommand::LineTo { x: end_x, y: end_y }
            if x == end_x && y == end_y =>
        {
            Some(segments.len() - 1)
        }
        _ => None,
    }
}

pub fn geometry_path_commands(
    geometry: &VectorGeometry,
) -> std::borrow::Cow<'_, [VectorPathCommand]> {
    match geometry {
        VectorGeometry::Path { commands, .. } => std::borrow::Cow::Borrowed(commands),
        _ => std::borrow::Cow::Owned(geometry_to_bezier_path(geometry).0),
    }
}

pub fn geometry_to_bezier_path(geometry: &VectorGeometry) -> (Vec<VectorPathCommand>, bool) {
    match geometry {
        VectorGeometry::Rect {
            x,
            y,
            width,
            height,
            corner_radius,
        } => {
            let (x0, w) = if *width >= 0.0 {
                (*x, *width)
            } else {
                (*x + *width, -*width)
            };
            let (y0, h) = if *height >= 0.0 {
                (*y, *height)
            } else {
                (*y + *height, -*height)
            };
            let x1 = x0 + w;
            let y1 = y0 + h;
            let r = corner_radius.max(0.0).min(w * 0.5).min(h * 0.5);
            if r <= 0.01 {
                (
                    vec![
                        VectorPathCommand::MoveTo { x: x0, y: y0 },
                        VectorPathCommand::LineTo { x: x1, y: y0 },
                        VectorPathCommand::LineTo { x: x1, y: y1 },
                        VectorPathCommand::LineTo { x: x0, y: y1 },
                        VectorPathCommand::Close,
                    ],
                    true,
                )
            } else {
                let k = (f64::from(r) * KAPPA) as f32;
                (
                    vec![
                        VectorPathCommand::MoveTo { x: x0 + r, y: y0 },
                        VectorPathCommand::LineTo { x: x1 - r, y: y0 },
                        VectorPathCommand::CubicTo {
                            cx1: x1 - r + k,
                            cy1: y0,
                            cx2: x1,
                            cy2: y0 + r - k,
                            x: x1,
                            y: y0 + r,
                        },
                        VectorPathCommand::LineTo { x: x1, y: y1 - r },
                        VectorPathCommand::CubicTo {
                            cx1: x1,
                            cy1: y1 - r + k,
                            cx2: x1 - r + k,
                            cy2: y1,
                            x: x1 - r,
                            y: y1,
                        },
                        VectorPathCommand::LineTo { x: x0 + r, y: y1 },
                        VectorPathCommand::CubicTo {
                            cx1: x0 + r - k,
                            cy1: y1,
                            cx2: x0,
                            cy2: y1 - r + k,
                            x: x0,
                            y: y1 - r,
                        },
                        VectorPathCommand::LineTo { x: x0, y: y0 + r },
                        VectorPathCommand::CubicTo {
                            cx1: x0,
                            cy1: y0 + r - k,
                            cx2: x0 + r - k,
                            cy2: y0,
                            x: x0 + r,
                            y: y0,
                        },
                        VectorPathCommand::Close,
                    ],
                    true,
                )
            }
        }
        VectorGeometry::Ellipse { cx, cy, rx, ry } => {
            let rx = rx.abs().max(0.5);
            let ry = ry.abs().max(0.5);
            let kx = (f64::from(rx) * KAPPA) as f32;
            let ky = (f64::from(ry) * KAPPA) as f32;
            (
                vec![
                    VectorPathCommand::MoveTo {
                        x: *cx,
                        y: *cy - ry,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: *cx + kx,
                        cy1: *cy - ry,
                        cx2: *cx + rx,
                        cy2: *cy - ky,
                        x: *cx + rx,
                        y: *cy,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: *cx + rx,
                        cy1: *cy + ky,
                        cx2: *cx + kx,
                        cy2: *cy + ry,
                        x: *cx,
                        y: *cy + ry,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: *cx - kx,
                        cy1: *cy + ry,
                        cx2: *cx - rx,
                        cy2: *cy + ky,
                        x: *cx - rx,
                        y: *cy,
                    },
                    VectorPathCommand::CubicTo {
                        cx1: *cx - rx,
                        cy1: *cy - ky,
                        cx2: *cx - kx,
                        cy2: *cy - ry,
                        x: *cx,
                        y: *cy - ry,
                    },
                    VectorPathCommand::Close,
                ],
                true,
            )
        }
        VectorGeometry::Polygon {
            cx,
            cy,
            radius,
            sides,
            star,
            inner_radius_ratio,
            rotation_deg,
        } => {
            let n = (*sides).max(3) as usize;
            let r_outer = radius.abs().max(0.5);
            let r_inner = r_outer * inner_radius_ratio.clamp(0.05, 0.99);
            let base_ang = rotation_deg.to_radians() - std::f32::consts::FRAC_PI_2;
            let total = if *star { n * 2 } else { n };
            let mut cmds = Vec::with_capacity(total + 1);
            for i in 0..total {
                let ang = base_ang + (i as f32) * std::f32::consts::TAU / (total as f32);
                let r = if *star && i % 2 == 1 {
                    r_inner
                } else {
                    r_outer
                };
                let x = *cx + r * ang.cos();
                let y = *cy + r * ang.sin();
                if i == 0 {
                    cmds.push(VectorPathCommand::MoveTo { x, y });
                } else {
                    cmds.push(VectorPathCommand::LineTo { x, y });
                }
            }
            cmds.push(VectorPathCommand::Close);
            (cmds, true)
        }
        VectorGeometry::Line { x0, y0, x1, y1, .. } => (
            vec![
                VectorPathCommand::MoveTo { x: *x0, y: *y0 },
                VectorPathCommand::LineTo { x: *x1, y: *y1 },
            ],
            false,
        ),
        VectorGeometry::Path { commands, closed } => (commands.clone(), *closed),
    }
}

/// Computes a tight axis-aligned bounding box `[min_x, min_y, max_x, max_y]` in layer-local
/// coordinates for `item` (after applying `item.transform`).
pub fn vector_item_bounds_local(item: &VectorItem) -> Option<[f32; 4]> {
    let subpaths = geometry_to_subpaths(&item.geometry, item.transform, 1.0);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for sp in &subpaths {
        for &[x, y] in &sp.points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if min_x.is_finite() && max_x >= min_x {
        Some([min_x as f32, min_y as f32, max_x as f32, max_y as f32])
    } else {
        None
    }
}
