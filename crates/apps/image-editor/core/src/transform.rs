//! Pure-Rust deterministic Transform Engine for `TiledSurface`, `TiledMask`, and `SelectionMask`.
//!
//! Supports:
//! - Lossless rigid transforms (`FlipHorizontal`, `FlipVertical`, `Rotate90Cw`, `Rotate90Ccw`, `Rotate180`)
//! - 2D Affine transforms (Scale, Rotate, Skew, Free Transform)
//! - 3×3 Projective Homography transforms (Distort, Perspective)
//!
//! All resampling is premultiplied-alpha-safe, tile-parallel via `rayon`, and preserves sparse
//! `256×256` `TiledSurface` storage (`0` empty tiles allocated).

use editor_protocol::{EditorResample, QuickTransformKind, TransformSpec};
use rayon::prelude::*;

use crate::selection::{SelectionMask, SelectionReader};
use crate::tile::{
    CPU_TILE_MASK_BYTES, CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord,
    TiledMask, TiledSurface,
};

const MAX_TRANSFORM_COORD: i32 = 32_768;

/// Computes the new origin `[nx0, ny0]` for a rigid transform of `bounds = [x0, y0, x1, y1]`.
/// When `keep_centered` is true (layer transform), the transformed box stays centered on the
/// original box center; when false (whole-document rotation), it aligns to `[0, 0]`.
pub fn rigid_new_origin(
    bounds: [i32; 4],
    kind: QuickTransformKind,
    keep_centered: bool,
) -> [i32; 2] {
    let w = (bounds[2] - bounds[0]).max(0);
    let h = (bounds[3] - bounds[1]).max(0);
    if !keep_centered {
        return [0, 0];
    }
    match kind {
        QuickTransformKind::FlipHorizontal
        | QuickTransformKind::FlipVertical
        | QuickTransformKind::Rotate180 => [bounds[0], bounds[1]],
        QuickTransformKind::Rotate90Cw | QuickTransformKind::Rotate90Ccw => {
            let cx2 = i64::from(bounds[0]) + i64::from(bounds[2]);
            let cy2 = i64::from(bounds[1]) + i64::from(bounds[3]);
            let nx0 = ((cx2 - i64::from(h)) / 2) as i32;
            let ny0 = ((cy2 - i64::from(w)) / 2) as i32;
            [nx0, ny0]
        }
    }
}

/// Maps a source canvas pixel `(sx, sy)` inside `bounds = [x0, y0, x1, y1]` to destination canvas
/// pixel `(dx, dy)` under `kind` with destination origin `new_origin`.
#[inline]
fn rigid_map_pixel(
    sx: i32,
    sy: i32,
    bounds: [i32; 4],
    kind: QuickTransformKind,
    new_origin: [i32; 2],
) -> (i32, i32) {
    let w = bounds[2] - bounds[0];
    let h = bounds[3] - bounds[1];
    let rx = sx - bounds[0];
    let ry = sy - bounds[1];
    let (drx, dry) = match kind {
        QuickTransformKind::FlipHorizontal => (w - 1 - rx, ry),
        QuickTransformKind::FlipVertical => (rx, h - 1 - ry),
        QuickTransformKind::Rotate180 => (w - 1 - rx, h - 1 - ry),
        QuickTransformKind::Rotate90Cw => (h - 1 - ry, rx),
        QuickTransformKind::Rotate90Ccw => (ry, w - 1 - rx),
    };
    (new_origin[0] + drx, new_origin[1] + dry)
}

/// Returns the exact 2D affine matrix `[a, b, c, d, tx, ty]` in canvas space corresponding to
/// `kind` on `bounds` with destination origin `new_origin` (used for lossless Vector Layer rigid transform).
pub fn rigid_affine_matrix(
    bounds: [i32; 4],
    kind: QuickTransformKind,
    new_origin: [i32; 2],
) -> [f64; 6] {
    let x0 = f64::from(bounds[0]);
    let y0 = f64::from(bounds[1]);
    let w = f64::from(bounds[2] - bounds[0]);
    let h = f64::from(bounds[3] - bounds[1]);
    let nx0 = f64::from(new_origin[0]);
    let ny0 = f64::from(new_origin[1]);
    match kind {
        QuickTransformKind::FlipHorizontal => [-1.0, 0.0, 0.0, 1.0, nx0 + w + x0, ny0 - y0],
        QuickTransformKind::FlipVertical => [1.0, 0.0, 0.0, -1.0, nx0 - x0, ny0 + h + y0],
        QuickTransformKind::Rotate180 => [-1.0, 0.0, 0.0, -1.0, nx0 + w + x0, ny0 + h + y0],
        QuickTransformKind::Rotate90Cw => [0.0, 1.0, -1.0, 0.0, nx0 + h + y0, ny0 - x0],
        QuickTransformKind::Rotate90Ccw => [0.0, -1.0, 1.0, 0.0, nx0 - y0, ny0 + w + x0],
    }
}

/// Lossless rigid transform of a `TiledSurface` (in canvas space with `(offset_x, offset_y)`).
/// Returns `(new_surface, new_offset_x, new_offset_y)` with `new_offset = (0, 0)` or `new_origin`.
pub fn rigid_transform_surface(
    src: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    bounds: [i32; 4],
    kind: QuickTransformKind,
    new_origin: [i32; 2],
) -> (TiledSurface, i32, i32) {
    let mut dst = TiledSurface::new();
    for (&coord, entry) in src.tiles() {
        let base_x = (i64::from(coord.tx) * CPU_TILE_SIZE_I64) as i32 + offset_x;
        let base_y = (i64::from(coord.ty) * CPU_TILE_SIZE_I64) as i32 + offset_y;
        let data = &entry.data;
        for ly in 0..(CPU_TILE_SIZE as i32) {
            let sy = base_y + ly;
            let row = (ly as usize) * (CPU_TILE_SIZE as usize);
            for lx in 0..(CPU_TILE_SIZE as i32) {
                let off = (row + lx as usize) * 4;
                let a = data[off + 3];
                if a == 0 {
                    continue;
                }
                let sx = base_x + lx;
                let (dx, dy) = rigid_map_pixel(sx, sy, bounds, kind, new_origin);
                dst.set_pixel(
                    i64::from(dx - new_origin[0]),
                    i64::from(dy - new_origin[1]),
                    [data[off], data[off + 1], data[off + 2], a],
                );
            }
        }
    }
    (dst, new_origin[0], new_origin[1])
}

/// Lossless rigid transform of a `TiledMask` (in canvas space with `(offset_x, offset_y)`).
pub fn rigid_transform_mask(
    src: &TiledMask,
    offset_x: i32,
    offset_y: i32,
    bounds: [i32; 4],
    kind: QuickTransformKind,
    new_origin: [i32; 2],
) -> (TiledMask, i32, i32) {
    let default_v = src.default_value();
    let mut dst = TiledMask::with_default(default_v);
    for (&coord, entry) in src.tiles() {
        let base_x = (i64::from(coord.tx) * CPU_TILE_SIZE_I64) as i32 + offset_x;
        let base_y = (i64::from(coord.ty) * CPU_TILE_SIZE_I64) as i32 + offset_y;
        let data = &entry.data;
        for ly in 0..(CPU_TILE_SIZE as i32) {
            let sy = base_y + ly;
            let row = (ly as usize) * (CPU_TILE_SIZE as usize);
            for lx in 0..(CPU_TILE_SIZE as i32) {
                let v = data[row + lx as usize];
                if v == default_v {
                    continue;
                }
                let sx = base_x + lx;
                let (dx, dy) = rigid_map_pixel(sx, sy, bounds, kind, new_origin);
                dst.set_alpha(
                    i64::from(dx - new_origin[0]),
                    i64::from(dy - new_origin[1]),
                    v,
                );
            }
        }
    }
    (dst, new_origin[0], new_origin[1])
}

/// Lossless rigid transform of a `SelectionMask`.
pub fn rigid_transform_selection(
    sel: &SelectionMask,
    bounds: [i32; 4],
    kind: QuickTransformKind,
    new_origin: [i32; 2],
    doc_w: u32,
    doc_h: u32,
) -> Option<SelectionMask> {
    let mut dst = TiledMask::with_default(0);
    let mut reader = SelectionReader::new(sel);
    for sy in bounds[1]..bounds[3] {
        for sx in bounds[0]..bounds[2] {
            let a = reader.get(sx, sy);
            if a == 0 {
                continue;
            }
            let (dx, dy) = rigid_map_pixel(sx, sy, bounds, kind, new_origin);
            if dx >= 0 && dy >= 0 && dx < doc_w as i32 && dy < doc_h as i32 {
                dst.set_alpha(i64::from(dx), i64::from(dy), a);
            }
        }
    }
    SelectionMask::from_tiled_mask(dst, doc_w, doc_h)
}

/// Inverts a 2D affine matrix `[a, b, c, d, tx, ty]`.
pub fn invert_affine_2d(m: [f64; 6]) -> Result<[f64; 6], &'static str> {
    let [a, b, c, d, tx, ty] = m;
    if !m.iter().all(|v| v.is_finite()) {
        return Err("transform matrix contains non-finite values");
    }
    let det = a * d - b * c;
    if det.abs() < 1e-12 {
        return Err("singular affine transform matrix");
    }
    let inv = 1.0 / det;
    let ia = d * inv;
    let ib = -b * inv;
    let ic = -c * inv;
    let id = a * inv;
    let itx = -(ia * tx + ic * ty);
    let ity = -(ib * tx + id * ty);
    Ok([ia, ib, ic, id, itx, ity])
}

/// Checks if a 4-point quad `[tl, tr, br, bl]` is finite and strictly convex (non-self-intersecting).
pub fn is_convex_quad(q: [[f64; 2]; 4]) -> bool {
    for p in q {
        if !p[0].is_finite() || !p[1].is_finite() {
            return false;
        }
    }
    let mut sign = 0.0f64;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let c = q[(i + 2) % 4];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() < 1e-6 {
            return false;
        }
        if sign == 0.0 {
            sign = cross;
        } else if sign * cross < 0.0 {
            return false;
        }
    }
    true
}

/// Solves an 8×8 linear system `A * x = b` via Gaussian elimination with partial pivoting.
fn solve_linear_8x8(mut a: [[f64; 8]; 8], mut b: [f64; 8]) -> Result<[f64; 8], &'static str> {
    for col in 0..8 {
        let mut pivot_row = col;
        let mut max_val = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > max_val {
                max_val = v;
                pivot_row = r;
            }
        }
        if max_val < 1e-12 {
            return Err("degenerate homography quad");
        }
        if pivot_row != col {
            a.swap(col, pivot_row);
            b.swap(col, pivot_row);
        }
        let pivot = a[col][col];
        for r in (col + 1)..8 {
            let factor = a[r][col] / pivot;
            a[r][col] = 0.0;
            for c in (col + 1)..8 {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 8];
    for r in (0..8).rev() {
        let mut sum = b[r];
        for c in (r + 1)..8 {
            sum -= a[r][c] * x[c];
        }
        x[r] = sum / a[r][r];
    }
    Ok(x)
}

/// Inverts a 3×3 row-major matrix.
fn invert_3x3(m: [f64; 9]) -> Result<[f64; 9], &'static str> {
    let c00 = m[4] * m[8] - m[5] * m[7];
    let c01 = -(m[3] * m[8] - m[5] * m[6]);
    let c02 = m[3] * m[7] - m[4] * m[6];

    let c10 = -(m[1] * m[8] - m[2] * m[7]);
    let c11 = m[0] * m[8] - m[2] * m[6];
    let c12 = -(m[0] * m[7] - m[1] * m[6]);

    let c20 = m[1] * m[5] - m[2] * m[4];
    let c21 = -(m[0] * m[5] - m[2] * m[3]);
    let c22 = m[0] * m[4] - m[1] * m[3];

    let det = m[0] * c00 + m[1] * c01 + m[2] * c02;
    if det.abs() < 1e-12 || !det.is_finite() {
        return Err("singular homography matrix");
    }
    let inv = 1.0 / det;
    Ok([
        c00 * inv,
        c10 * inv,
        c20 * inv,
        c01 * inv,
        c11 * inv,
        c21 * inv,
        c02 * inv,
        c12 * inv,
        c22 * inv,
    ])
}

/// Builds forward and inverse 3×3 homography matrices mapping `src_rect = [x0, y0, x1, y1]`
/// corners (TL, TR, BR, BL) to `dst_quad`.
pub fn build_homography_pair(
    src_rect: [f64; 4],
    dst_quad: [[f64; 2]; 4],
) -> Result<([f64; 9], [f64; 9]), &'static str> {
    let [x0, y0, x1, y1] = src_rect;
    if !src_rect.iter().all(|v| v.is_finite()) || (x1 - x0).abs() < 1e-4 || (y1 - y0).abs() < 1e-4 {
        return Err("invalid homography source rectangle");
    }
    if !is_convex_quad(dst_quad) {
        return Err("destination quad must be convex and non-degenerate");
    }
    let src_pts = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let mut a = [[0.0f64; 8]; 8];
    let mut b = [0.0f64; 8];
    for i in 0..4 {
        let sx = src_pts[i][0];
        let sy = src_pts[i][1];
        let dx = dst_quad[i][0];
        let dy = dst_quad[i][1];

        let r0 = i * 2;
        a[r0] = [sx, sy, 1.0, 0.0, 0.0, 0.0, -dx * sx, -dx * sy];
        b[r0] = dx;

        let r1 = i * 2 + 1;
        a[r1] = [0.0, 0.0, 0.0, sx, sy, 1.0, -dy * sx, -dy * sy];
        b[r1] = dy;
    }
    let h8 = solve_linear_8x8(a, b)?;
    let fwd = [h8[0], h8[1], h8[2], h8[3], h8[4], h8[5], h8[6], h8[7], 1.0];
    let inv = invert_3x3(fwd)?;
    Ok((fwd, inv))
}

/// Builds an identity 4×4 bicubic Bézier control grid covering `src_rect = [x0, y0, x1, y1]`.
pub fn identity_warp_grid(src_rect: [f64; 4]) -> [[f64; 2]; 16] {
    let [x0, y0, x1, y1] = src_rect;
    let mut grid = [[0.0f64; 2]; 16];
    for row in 0..4 {
        let v = row as f64 / 3.0;
        let y = y0 + (y1 - y0) * v;
        for col in 0..4 {
            let u = col as f64 / 3.0;
            let x = x0 + (x1 - x0) * u;
            grid[row * 4 + col] = [x, y];
        }
    }
    grid
}

/// Evaluates a 4×4 bicubic Bézier warp mesh at `(u, v) in [0, 1]^2`.
#[inline]
pub fn eval_bicubic_mesh(grid: &[[f64; 2]; 16], u: f64, v: f64) -> [f64; 2] {
    let bu = bernstein3(u);
    let bv = bernstein3(v);
    let mut rx = 0.0;
    let mut ry = 0.0;
    for (row, &wv) in bv.iter().enumerate() {
        let base = row * 4;
        for (col, &wu) in bu.iter().enumerate() {
            let w = wv * wu;
            rx += w * grid[base + col][0];
            ry += w * grid[base + col][1];
        }
    }
    [rx, ry]
}

#[inline]
fn bernstein3(t: f64) -> [f64; 4] {
    let s = 1.0 - t;
    let s2 = s * s;
    let t2 = t * t;
    [s2 * s, 3.0 * s2 * t, 3.0 * s * t2, t2 * t]
}

#[inline]
fn bernstein3_deriv(t: f64) -> [f64; 4] {
    let s = 1.0 - t;
    [
        -3.0 * s * s,
        3.0 * s * (s - 2.0 * t),
        3.0 * t * (2.0 * s - t),
        3.0 * t * t,
    ]
}

#[inline]
fn eval_bicubic_mesh_deriv(
    grid: &[[f64; 2]; 16],
    u: f64,
    v: f64,
) -> ([f64; 2], [f64; 2], [f64; 2]) {
    let bu = bernstein3(u);
    let bv = bernstein3(v);
    let dbu = bernstein3_deriv(u);
    let dbv = bernstein3_deriv(v);
    let mut p = [0.0, 0.0];
    let mut du = [0.0, 0.0];
    let mut dv = [0.0, 0.0];
    for row in 0..4 {
        let base = row * 4;
        for col in 0..4 {
            let pt = grid[base + col];
            let w = bv[row] * bu[col];
            let wu = bv[row] * dbu[col];
            let wv = dbv[row] * bu[col];
            p[0] += w * pt[0];
            p[1] += w * pt[1];
            du[0] += wu * pt[0];
            du[1] += wu * pt[1];
            dv[0] += wv * pt[0];
            dv[1] += wv * pt[1];
        }
    }
    (p, du, dv)
}

/// Generates a deterministic 4×4 bicubic Bézier warp grid for classic presets (`Arc`, `Arch`,
/// `Bulge`, `Flag`, `Wave`, `Fish`) with `bend` in `-1.0..=1.0`.
pub fn warp_preset_grid(src_rect: [f64; 4], preset: &str, bend: f64) -> [[f64; 2]; 16] {
    let mut grid = identity_warp_grid(src_rect);
    let w = (src_rect[2] - src_rect[0]).max(1.0);
    let h = (src_rect[3] - src_rect[1]).max(1.0);
    let b = bend.clamp(-1.0, 1.0);
    match preset {
        "Arc" => {
            for row in 0..4 {
                let v = row as f64 / 3.0;
                let dy = -b * h * 0.45 * (1.0 - 0.25 * v);
                grid[row * 4 + 1][1] += dy;
                grid[row * 4 + 2][1] += dy;
            }
        }
        "Arch" => {
            let dy = -b * h * 0.5;
            for row in 0..4 {
                grid[row * 4 + 1][1] += dy;
                grid[row * 4 + 2][1] += dy;
            }
        }
        "Bulge" => {
            let dy = b * h * 0.4;
            let dx = b * w * 0.25;
            grid[1][1] -= dy;
            grid[2][1] -= dy;
            grid[13][1] += dy;
            grid[14][1] += dy;
            grid[4][0] -= dx;
            grid[8][0] -= dx;
            grid[7][0] += dx;
            grid[11][0] += dx;
        }
        "Flag" => {
            let dy = b * h * 0.45;
            for row in 0..4 {
                grid[row * 4 + 1][1] -= dy;
                grid[row * 4 + 2][1] += dy;
            }
        }
        "Wave" => {
            let dy = b * h * 0.35;
            let dx = b * w * 0.15;
            for row in 0..4 {
                grid[row * 4 + 1][1] -= dy;
                grid[row * 4 + 2][1] += dy;
                grid[row * 4 + 1][0] += dx;
                grid[row * 4 + 2][0] -= dx;
            }
        }
        "Fish" => {
            let dy = b * h * 0.45;
            grid[1][1] -= dy;
            grid[13][1] += dy;
            grid[2][1] += dy * 0.6;
            grid[14][1] -= dy * 0.6;
        }
        _ => {}
    }
    grid
}

#[derive(Debug, Clone)]
pub enum CompiledTransform {
    Affine {
        fwd: [f64; 6],
        inv: [f64; 6],
    },
    Homography {
        fwd: [f64; 9],
        inv: [f64; 9],
    },
    MeshWarp {
        src_rect: [f64; 4],
        grid: [[f64; 2]; 16],
        /// Coarse 9×9 forward lookup samples `(u, v) in {0/8..8/8}^2` for fast Newton-Raphson seeding.
        seeds: Box<[[f64; 2]; 81]>,
    },
}

impl CompiledTransform {
    pub fn compile(spec: &TransformSpec) -> Result<Self, &'static str> {
        match *spec {
            TransformSpec::Affine { matrix } => {
                let inv = invert_affine_2d(matrix)?;
                Ok(Self::Affine { fwd: matrix, inv })
            }
            TransformSpec::Homography { src_rect, dst_quad } => {
                let (fwd, inv) = build_homography_pair(src_rect, dst_quad)?;
                Ok(Self::Homography { fwd, inv })
            }
            TransformSpec::MeshWarp { src_rect, grid } => {
                if (src_rect[2] - src_rect[0]).abs() < 1e-6
                    || (src_rect[3] - src_rect[1]).abs() < 1e-6
                {
                    return Err("degenerate warp src_rect");
                }
                let mut seeds = Box::new([[0.0f64; 2]; 81]);
                for j in 0..9 {
                    let v = j as f64 / 8.0;
                    for i in 0..9 {
                        let u = i as f64 / 8.0;
                        seeds[j * 9 + i] = eval_bicubic_mesh(&grid, u, v);
                    }
                }
                Ok(Self::MeshWarp {
                    src_rect,
                    grid,
                    seeds,
                })
            }
        }
    }

    #[inline]
    pub fn forward(&self, x: f64, y: f64) -> Option<[f64; 2]> {
        match self {
            Self::Affine { fwd, .. } => Some([
                fwd[0] * x + fwd[2] * y + fwd[4],
                fwd[1] * x + fwd[3] * y + fwd[5],
            ]),
            Self::Homography { fwd, .. } => {
                let w = fwd[6] * x + fwd[7] * y + fwd[8];
                if w.abs() < 1e-9 {
                    return None;
                }
                Some([
                    (fwd[0] * x + fwd[1] * y + fwd[2]) / w,
                    (fwd[3] * x + fwd[4] * y + fwd[5]) / w,
                ])
            }
            Self::MeshWarp { src_rect, grid, .. } => {
                let u = (x - src_rect[0]) / (src_rect[2] - src_rect[0]);
                let v = (y - src_rect[1]) / (src_rect[3] - src_rect[1]);
                Some(eval_bicubic_mesh(grid, u, v))
            }
        }
    }

    #[inline]
    pub fn inverse(&self, dx: f64, dy: f64) -> Option<[f64; 2]> {
        match self {
            Self::Affine { inv, .. } => Some([
                inv[0] * dx + inv[2] * dy + inv[4],
                inv[1] * dx + inv[3] * dy + inv[5],
            ]),
            Self::Homography { inv, .. } => {
                let w = inv[6] * dx + inv[7] * dy + inv[8];
                if w.abs() < 1e-9 {
                    return None;
                }
                Some([
                    (inv[0] * dx + inv[1] * dy + inv[2]) / w,
                    (inv[3] * dx + inv[4] * dy + inv[5]) / w,
                ])
            }
            Self::MeshWarp {
                src_rect,
                grid,
                seeds,
            } => {
                // Find closest 9×9 seed
                let mut best_idx = 0usize;
                let mut best_d2 = f64::INFINITY;
                for (idx, s) in seeds.iter().enumerate() {
                    let ex = s[0] - dx;
                    let ey = s[1] - dy;
                    let d2 = ex * ex + ey * ey;
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_idx = idx;
                    }
                }
                let mut u = (best_idx % 9) as f64 / 8.0;
                let mut v = (best_idx / 9) as f64 / 8.0;
                for _ in 0..6 {
                    let (p, du, dv) = eval_bicubic_mesh_deriv(grid, u, v);
                    let fx = p[0] - dx;
                    let fy = p[1] - dy;
                    if fx * fx + fy * fy < 1e-8 {
                        break;
                    }
                    let det = du[0] * dv[1] - du[1] * dv[0];
                    if det.abs() < 1e-10 {
                        break;
                    }
                    let step_u = (fx * dv[1] - fy * dv[0]) / det;
                    let step_v = (du[0] * fy - du[1] * fx) / det;
                    u = (u - step_u).clamp(-0.05, 1.05);
                    v = (v - step_v).clamp(-0.05, 1.05);
                }
                if !(-0.002..=1.002).contains(&u) || !(-0.002..=1.002).contains(&v) {
                    return None;
                }
                let (p, _, _) = eval_bicubic_mesh_deriv(grid, u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
                let err2 = (p[0] - dx) * (p[0] - dx) + (p[1] - dy) * (p[1] - dy);
                if err2 > 2.25 {
                    return None;
                }
                Some([
                    src_rect[0] + u.clamp(0.0, 1.0) * (src_rect[2] - src_rect[0]),
                    src_rect[1] + v.clamp(0.0, 1.0) * (src_rect[3] - src_rect[1]),
                ])
            }
        }
    }

    /// Projects source integer bounds `[x0, y0, x1, y1]` to destination integer AABB `[dx0, dy0, dx1, dy1]`.
    pub fn project_bounds(&self, src_bounds: [i32; 4]) -> Option<[i32; 4]> {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        if let Self::MeshWarp { grid, .. } = self {
            // Convex hull property of bicubic Bézier surfaces guarantees the mesh lies inside its 16 control points.
            for p in grid {
                if !p[0].is_finite() || !p[1].is_finite() {
                    return None;
                }
                min_x = min_x.min(p[0]);
                min_y = min_y.min(p[1]);
                max_x = max_x.max(p[0]);
                max_y = max_y.max(p[1]);
            }
        } else {
            let corners = [
                [f64::from(src_bounds[0]), f64::from(src_bounds[1])],
                [f64::from(src_bounds[2]), f64::from(src_bounds[1])],
                [f64::from(src_bounds[2]), f64::from(src_bounds[3])],
                [f64::from(src_bounds[0]), f64::from(src_bounds[3])],
            ];
            for c in corners {
                let p = self.forward(c[0], c[1])?;
                if !p[0].is_finite() || !p[1].is_finite() {
                    return None;
                }
                min_x = min_x.min(p[0]);
                min_y = min_y.min(p[1]);
                max_x = max_x.max(p[0]);
                max_y = max_y.max(p[1]);
            }
        }
        let dx0 = (min_x.floor() as i32 - 2).clamp(-MAX_TRANSFORM_COORD, MAX_TRANSFORM_COORD);
        let dy0 = (min_y.floor() as i32 - 2).clamp(-MAX_TRANSFORM_COORD, MAX_TRANSFORM_COORD);
        let dx1 = (max_x.ceil() as i32 + 2).clamp(-MAX_TRANSFORM_COORD, MAX_TRANSFORM_COORD);
        let dy1 = (max_y.ceil() as i32 + 2).clamp(-MAX_TRANSFORM_COORD, MAX_TRANSFORM_COORD);
        if dx1 <= dx0 || dy1 <= dy0 {
            None
        } else {
            Some([dx0, dy0, dx1, dy1])
        }
    }
}

#[inline]
fn cubic_catmull_rom(t: f64) -> f64 {
    let a = t.abs();
    if a < 1.0 {
        1.5 * a * a * a - 2.5 * a * a + 1.0
    } else if a < 2.0 {
        -0.5 * a * a * a + 2.5 * a * a - 4.0 * a + 2.0
    } else {
        0.0
    }
}

#[inline]
fn lanczos2(t: f64) -> f64 {
    let a = t.abs();
    if a < 1e-6 {
        1.0
    } else if a < 2.0 {
        let pi_a = std::f64::consts::PI * a;
        let pi_a_2 = pi_a * 0.5;
        (pi_a.sin() / pi_a) * (pi_a_2.sin() / pi_a_2)
    } else {
        0.0
    }
}

#[inline]
fn gaussian_weight(t: f64) -> f64 {
    let a = t.abs();
    if a < 2.0 { (-2.0 * a * a).exp() } else { 0.0 }
}

/// Premultiplied-alpha-safe sampler for `TiledSurface` at canvas coordinates `(sx, sy)`.
#[inline]
fn sample_surface_rgba(
    src: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    sx: f64,
    sy: f64,
    resample: EditorResample,
) -> [u8; 4] {
    let lx = sx - f64::from(offset_x) - 0.5;
    let ly = sy - f64::from(offset_y) - 0.5;

    match resample {
        EditorResample::Nearest => {
            let ix = lx.round() as i64;
            let iy = ly.round() as i64;
            src.get_pixel(ix, iy)
        }
        EditorResample::Bilinear => {
            let x0 = lx.floor() as i64;
            let y0 = ly.floor() as i64;
            let fx = lx - (x0 as f64);
            let fy = ly - (y0 as f64);
            let p00 = src.get_pixel(x0, y0);
            let p10 = src.get_pixel(x0 + 1, y0);
            let p01 = src.get_pixel(x0, y0 + 1);
            let p11 = src.get_pixel(x0 + 1, y0 + 1);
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
            let mut pr = 0.0;
            let mut pg = 0.0;
            let mut pb = 0.0;
            let mut pa = 0.0;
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
        EditorResample::Bicubic | EditorResample::Gaussian | EditorResample::Lanczos => {
            let x0 = lx.floor() as i64;
            let y0 = ly.floor() as i64;
            let fx = lx - (x0 as f64);
            let fy = ly - (y0 as f64);

            let mut wx = [0.0f64; 4];
            let mut wy = [0.0f64; 4];
            let mut sum_wx = 0.0;
            let mut sum_wy = 0.0;
            for k in 0..4 {
                let d = (k as i32 - 1) as f64;
                let vx = match resample {
                    EditorResample::Bicubic => cubic_catmull_rom(fx - d),
                    EditorResample::Gaussian => gaussian_weight(fx - d),
                    EditorResample::Lanczos => lanczos2(fx - d),
                    _ => 0.0,
                };
                let vy = match resample {
                    EditorResample::Bicubic => cubic_catmull_rom(fy - d),
                    EditorResample::Gaussian => gaussian_weight(fy - d),
                    EditorResample::Lanczos => lanczos2(fy - d),
                    _ => 0.0,
                };
                wx[k] = vx;
                wy[k] = vy;
                sum_wx += vx;
                sum_wy += vy;
            }
            if sum_wx.abs() > 1e-9 {
                for w in &mut wx {
                    *w /= sum_wx;
                }
            }
            if sum_wy.abs() > 1e-9 {
                for w in &mut wy {
                    *w /= sum_wy;
                }
            }

            let mut pr = 0.0;
            let mut pg = 0.0;
            let mut pb = 0.0;
            let mut pa = 0.0;
            for (ky, &wy_k) in wy.iter().enumerate() {
                let sy_i = y0 + (ky as i64 - 1);
                for (kx, &wx_k) in wx.iter().enumerate() {
                    let sx_i = x0 + (kx as i64 - 1);
                    let p = src.get_pixel(sx_i, sy_i);
                    if p[3] == 0 {
                        continue;
                    }
                    let w = wx_k * wy_k;
                    let a = f64::from(p[3]) / 255.0;
                    let wa = w * a;
                    pr += f64::from(p[0]) * wa;
                    pg += f64::from(p[1]) * wa;
                    pb += f64::from(p[2]) * wa;
                    pa += wa;
                }
            }
            let pa_clamped = pa.clamp(0.0, 1.0);
            if pa_clamped <= 1e-6 {
                return [0, 0, 0, 0];
            }
            let inv_a = 1.0 / pa;
            [
                (pr * inv_a).round().clamp(0.0, 255.0) as u8,
                (pg * inv_a).round().clamp(0.0, 255.0) as u8,
                (pb * inv_a).round().clamp(0.0, 255.0) as u8,
                (pa_clamped * 255.0).round().clamp(0.0, 255.0) as u8,
            ]
        }
    }
}

/// Samples a `TiledMask` at canvas coordinates `(sx, sy)` using bilinear or nearest interpolation.
#[inline]
fn sample_mask_alpha(
    src: &TiledMask,
    offset_x: i32,
    offset_y: i32,
    sx: f64,
    sy: f64,
    resample: EditorResample,
) -> u8 {
    let lx = sx - f64::from(offset_x) - 0.5;
    let ly = sy - f64::from(offset_y) - 0.5;
    if matches!(resample, EditorResample::Nearest) {
        return src.get_alpha(lx.round() as i64, ly.round() as i64);
    }
    let x0 = lx.floor() as i64;
    let y0 = ly.floor() as i64;
    let fx = lx - (x0 as f64);
    let fy = ly - (y0 as f64);
    let a00 = f64::from(src.get_alpha(x0, y0));
    let a10 = f64::from(src.get_alpha(x0 + 1, y0));
    let a01 = f64::from(src.get_alpha(x0, y0 + 1));
    let a11 = f64::from(src.get_alpha(x0 + 1, y0 + 1));
    let v = a00 * (1.0 - fx) * (1.0 - fy)
        + a10 * fx * (1.0 - fy)
        + a01 * (1.0 - fx) * fy
        + a11 * fx * fy;
    v.round().clamp(0.0, 255.0) as u8
}

/// Transforms a `TiledSurface` using `compiled` (in canvas space) with `rayon` tile parallelism.
/// Returns `(new_surface, new_offset_x = 0, new_offset_y = 0)`.
pub fn transform_surface(
    src: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    compiled: &CompiledTransform,
    resample: EditorResample,
) -> (TiledSurface, i32, i32) {
    let Some(src_bounds) = src.canvas_bounds_px(offset_x, offset_y) else {
        return (TiledSurface::new(), 0, 0);
    };
    let Some(dst_bounds) = compiled.project_bounds(src_bounds) else {
        return (TiledSurface::new(), 0, 0);
    };

    let tx0 = dst_bounds[0].div_euclid(CPU_TILE_SIZE as i32);
    let ty0 = dst_bounds[1].div_euclid(CPU_TILE_SIZE as i32);
    let tx1 = (dst_bounds[2] - 1).div_euclid(CPU_TILE_SIZE as i32);
    let ty1 = (dst_bounds[3] - 1).div_euclid(CPU_TILE_SIZE as i32);

    let mut coords = Vec::with_capacity(((tx1 - tx0 + 1) * (ty1 - ty0 + 1)) as usize);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            coords.push(TileCoord::new(tx, ty));
        }
    }

    let computed: Vec<(TileCoord, Vec<u8>)> = coords
        .par_iter()
        .filter_map(|&coord| {
            let base_x = (i64::from(coord.tx) * CPU_TILE_SIZE_I64) as i32;
            let base_y = (i64::from(coord.ty) * CPU_TILE_SIZE_I64) as i32;
            let y_start = dst_bounds[1].max(base_y);
            let y_end = dst_bounds[3].min(base_y + CPU_TILE_SIZE as i32);
            let x_start = dst_bounds[0].max(base_x);
            let x_end = dst_bounds[2].min(base_x + CPU_TILE_SIZE as i32);

            let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
            let mut any_nonzero = false;
            for py in y_start..y_end {
                let ly = (py - base_y) as usize;
                let row = ly * (CPU_TILE_SIZE as usize);
                let dy = f64::from(py) + 0.5;
                for px in x_start..x_end {
                    let dx = f64::from(px) + 0.5;
                    let Some([sx, sy]) = compiled.inverse(dx, dy) else {
                        continue;
                    };
                    if sx < f64::from(src_bounds[0]) - 2.0
                        || sx > f64::from(src_bounds[2]) + 2.0
                        || sy < f64::from(src_bounds[1]) - 2.0
                        || sy > f64::from(src_bounds[3]) + 2.0
                    {
                        continue;
                    }
                    let rgba = sample_surface_rgba(src, offset_x, offset_y, sx, sy, resample);
                    if rgba[3] > 0 {
                        let lx = (px - base_x) as usize;
                        let off = (row + lx) * 4;
                        buf[off..off + 4].copy_from_slice(&rgba);
                        any_nonzero = true;
                    }
                }
            }
            if any_nonzero {
                Some((coord, buf))
            } else {
                None
            }
        })
        .collect();

    let dst = TiledSurface::from_tile_buffers(computed);
    (dst, 0, 0)
}

/// Transforms a `TiledMask` using `compiled` (in canvas space) with `rayon` tile parallelism.
pub fn transform_mask(
    src: &TiledMask,
    offset_x: i32,
    offset_y: i32,
    src_bounds: [i32; 4],
    compiled: &CompiledTransform,
    resample: EditorResample,
) -> (TiledMask, i32, i32) {
    let default_v = src.default_value();
    let Some(dst_bounds) = compiled.project_bounds(src_bounds) else {
        return (TiledMask::with_default(default_v), 0, 0);
    };

    let tx0 = dst_bounds[0].div_euclid(CPU_TILE_SIZE as i32);
    let ty0 = dst_bounds[1].div_euclid(CPU_TILE_SIZE as i32);
    let tx1 = (dst_bounds[2] - 1).div_euclid(CPU_TILE_SIZE as i32);
    let ty1 = (dst_bounds[3] - 1).div_euclid(CPU_TILE_SIZE as i32);

    let mut coords = Vec::with_capacity(((tx1 - tx0 + 1) * (ty1 - ty0 + 1)) as usize);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            coords.push(TileCoord::new(tx, ty));
        }
    }

    let computed: Vec<(TileCoord, Vec<u8>)> = coords
        .par_iter()
        .filter_map(|&coord| {
            let base_x = (i64::from(coord.tx) * CPU_TILE_SIZE_I64) as i32;
            let base_y = (i64::from(coord.ty) * CPU_TILE_SIZE_I64) as i32;
            let y_start = dst_bounds[1].max(base_y);
            let y_end = dst_bounds[3].min(base_y + CPU_TILE_SIZE as i32);
            let x_start = dst_bounds[0].max(base_x);
            let x_end = dst_bounds[2].min(base_x + CPU_TILE_SIZE as i32);

            let mut buf = vec![default_v; CPU_TILE_MASK_BYTES];
            let mut any_diff = false;
            for py in y_start..y_end {
                let ly = (py - base_y) as usize;
                let row = ly * (CPU_TILE_SIZE as usize);
                let dy = f64::from(py) + 0.5;
                for px in x_start..x_end {
                    let dx = f64::from(px) + 0.5;
                    let Some([sx, sy]) = compiled.inverse(dx, dy) else {
                        continue;
                    };
                    if sx < f64::from(src_bounds[0]) - 2.0
                        || sx > f64::from(src_bounds[2]) + 2.0
                        || sy < f64::from(src_bounds[1]) - 2.0
                        || sy > f64::from(src_bounds[3]) + 2.0
                    {
                        continue;
                    }
                    let a = sample_mask_alpha(src, offset_x, offset_y, sx, sy, resample);
                    if a != default_v {
                        let lx = (px - base_x) as usize;
                        buf[row + lx] = a;
                        any_diff = true;
                    }
                }
            }
            if any_diff { Some((coord, buf)) } else { None }
        })
        .collect();

    let mut dst = TiledMask::with_default(default_v);
    for (coord, buf) in computed {
        dst.set_tile_bytes(coord, buf);
    }
    (dst, 0, 0)
}

/// Transforms a `SelectionMask` using `compiled` (clamped to `[0..doc_w, 0..doc_h]`).
pub fn transform_selection(
    sel: &SelectionMask,
    compiled: &CompiledTransform,
    resample: EditorResample,
    doc_w: u32,
    doc_h: u32,
) -> Option<SelectionMask> {
    let src_bounds = sel.bounds_px()?;
    let raw_dst = compiled.project_bounds(src_bounds)?;
    let x0 = raw_dst[0].max(0);
    let y0 = raw_dst[1].max(0);
    let x1 = raw_dst[2].min(doc_w as i32);
    let y1 = raw_dst[3].min(doc_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut reader = SelectionReader::new(sel);
    let mut dst = TiledMask::with_default(0);
    for py in y0..y1 {
        let dy = f64::from(py) + 0.5;
        for px in x0..x1 {
            let dx = f64::from(px) + 0.5;
            let Some([sx, sy]) = compiled.inverse(dx, dy) else {
                continue;
            };
            let a = if matches!(resample, EditorResample::Nearest) {
                reader.get((sx - 0.5).round() as i32, (sy - 0.5).round() as i32)
            } else {
                let lx = sx - 0.5;
                let ly = sy - 0.5;
                let ix = lx.floor() as i32;
                let iy = ly.floor() as i32;
                let fx = lx - f64::from(ix);
                let fy = ly - f64::from(iy);
                let a00 = f64::from(reader.get(ix, iy));
                let a10 = f64::from(reader.get(ix + 1, iy));
                let a01 = f64::from(reader.get(ix, iy + 1));
                let a11 = f64::from(reader.get(ix + 1, iy + 1));
                (a00 * (1.0 - fx) * (1.0 - fy)
                    + a10 * fx * (1.0 - fy)
                    + a01 * (1.0 - fx) * fy
                    + a11 * fx * fy)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            if a > 0 {
                dst.set_alpha(i64::from(px), i64::from(py), a);
            }
        }
    }
    SelectionMask::from_tiled_mask(dst, doc_w, doc_h)
}
