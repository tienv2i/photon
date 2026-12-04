//! Photoshop-style selection engine: sparse `256×256` CoW [`SelectionMask`], rect/ellipse
//! rasterizers with anti-aliasing + feather, boolean combine, marching-ants contour extraction and
//! selection-masked pixel writes (`MaskedPixelWriter`) producing sparse `TilePixelDelta` history.
//!
//! Invariants:
//! - The selection lives in **canvas pixel coordinates** on [`EditorDocument`] (independent of the
//!   active layer, so it survives layer switch / reorder / visibility changes).
//! - A mask with `default_value == 255` (Select All family) allocates **0 tiles** until edited; raw
//!   values are always correct inside the canvas and `bounds_px` gates reads outside it.
//! - Masked writes never touch (never CoW-detach) tiles whose selection coverage is `0`.

use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use editor_protocol::{EditorCommand, LayerEditTarget, LayerId, SelectionMode, SelectionSummary};

use crate::blend::composite_rect_layers;
use crate::document::{EditorDocument, Layer, LayerContent};
use crate::history::{HistoryOp, HistoryRecord};
use crate::tile::{
    CPU_TILE_MASK_BYTES, CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, TileCoord, TileEntry, TiledMask,
    TiledSurface, pixel_to_tile,
};

/// Line segments `(a, b)` in canvas pixel coordinates (pixel corner = integer).
pub type ContourSegments = Vec<([f32; 2], [f32; 2])>;
type CmdResult = Result<(), (&'static str, String)>;

const TS: i32 = CPU_TILE_SIZE as i32;
const TSU: usize = CPU_TILE_SIZE as usize;
const MAX_OFFSET: i32 = 1 << 20;

/// Globally unique tile revisions for tiles produced by masked writes (never collides with the
/// small per-surface counters).
static WRITE_TILE_REV: AtomicU64 = AtomicU64::new(1 << 40);

fn next_write_rev() -> u64 {
    WRITE_TILE_REV.fetch_add(1, Ordering::Relaxed)
}

// ─────────────────────────────── rect helpers ───────────────────────────────

fn norm_rect(r: [i32; 4]) -> [i32; 4] {
    [
        r[0].min(r[2]),
        r[1].min(r[3]),
        r[0].max(r[2]),
        r[1].max(r[3]),
    ]
}

fn rect_isect(a: [i32; 4], b: [i32; 4]) -> Option<[i32; 4]> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

fn canvas_rect(w: u32, h: u32) -> [i32; 4] {
    [
        0,
        0,
        w.min(i32::MAX as u32) as i32,
        h.min(i32::MAX as u32) as i32,
    ]
}

fn tile_rect(c: TileCoord) -> [i32; 4] {
    let x = c.tx.saturating_mul(TS);
    let y = c.ty.saturating_mul(TS);
    [x, y, x.saturating_add(TS), y.saturating_add(TS)]
}

/// Inclusive tile range `(tx0, ty0, tx1, ty1)` covering a non-empty rect.
fn tile_range(r: [i32; 4]) -> (i32, i32, i32, i32) {
    (
        r[0].div_euclid(TS),
        r[1].div_euclid(TS),
        (r[2] - 1).div_euclid(TS),
        (r[3] - 1).div_euclid(TS),
    )
}

fn shift_rect(r: [i32; 4], dx: i32, dy: i32) -> [i32; 4] {
    [
        r[0].saturating_add(dx),
        r[1].saturating_add(dy),
        r[2].saturating_add(dx),
        r[3].saturating_add(dy),
    ]
}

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

fn tiles_in_rect(r: [i32; 4]) -> impl Iterator<Item = TileCoord> {
    let (tx0, ty0, tx1, ty1) = tile_range(r);
    (ty0..=ty1).flat_map(move |ty| (tx0..=tx1).map(move |tx| TileCoord::new(tx, ty)))
}

// ─────────────────────────────── SelectionMask ───────────────────────────────

#[derive(Debug, Clone)]
pub struct SelectionMask {
    mask: TiledMask,
    bounds_px: Option<[i32; 4]>,
    rect_hint: Option<[i32; 4]>,
    revision: u64,
}

/// Single-tile cached random-access reader (bounds-gated, `rect_hint` fast path).
pub struct SelectionReader<'a> {
    sel: &'a SelectionMask,
    coord: Option<TileCoord>,
    data: Option<&'a [u8]>,
}

impl<'a> SelectionReader<'a> {
    pub fn new(sel: &'a SelectionMask) -> Self {
        Self {
            sel,
            coord: None,
            data: None,
        }
    }

    #[inline]
    pub fn get(&mut self, x: i32, y: i32) -> u8 {
        let Some([bx0, by0, bx1, by1]) = self.sel.bounds_px else {
            return 0;
        };
        if x < bx0 || x >= bx1 || y < by0 || y >= by1 {
            return 0;
        }
        if self.sel.rect_hint.is_some() {
            return 255;
        }
        let (c, lx, ly) = pixel_to_tile(i64::from(x), i64::from(y));
        if self.coord != Some(c) {
            self.coord = Some(c);
            self.data = self.sel.mask.get_tile(c).map(|e| e.data.as_slice());
        }
        match self.data {
            Some(d) => d[ly * TSU + lx],
            None => self.sel.mask.default_value(),
        }
    }
}

fn compute_bounds(mask: &TiledMask, w: u32, h: u32) -> Option<[i32; 4]> {
    let canvas = canvas_rect(w, h);
    let mut out: Option<[i32; 4]> = None;
    let scan = |coord: TileCoord, data: &[u8]| -> Option<[i32; 4]> {
        let clip = rect_isect(tile_rect(coord), canvas)?;
        let tr = tile_rect(coord);
        let mut bb: Option<[i32; 4]> = None;
        for y in clip[1]..clip[3] {
            let row = &data[((y - tr[1]) as usize) * TSU..((y - tr[1]) as usize + 1) * TSU];
            let lo = (clip[0] - tr[0]) as usize;
            let hi = (clip[2] - tr[0]) as usize;
            let slice = &row[lo..hi];
            if let Some(first) = slice.iter().position(|&v| v != 0) {
                let last = slice.iter().rposition(|&v| v != 0).unwrap_or(first);
                bb = union_rect(
                    bb,
                    [clip[0] + first as i32, y, clip[0] + last as i32 + 1, y + 1],
                );
            }
        }
        bb
    };
    if mask.default_value() == 0 {
        for (&coord, e) in mask.tiles() {
            if let Some(b) = scan(coord, e.data.as_slice()) {
                out = union_rect(out, b);
            }
        }
    } else if let Some(cr) = rect_isect(canvas, canvas) {
        for coord in tiles_in_rect(cr) {
            let b = match mask.get_tile(coord) {
                Some(e) => scan(coord, e.data.as_slice()),
                None => rect_isect(tile_rect(coord), canvas),
            };
            if let Some(b) = b {
                out = union_rect(out, b);
            }
        }
    }
    out
}

impl SelectionMask {
    fn finish(mask: TiledMask, w: u32, h: u32, rect_hint: Option<[i32; 4]>) -> Option<Self> {
        let bounds = compute_bounds(&mask, w, h)?;
        Some(Self {
            mask,
            bounds_px: Some(bounds),
            rect_hint: rect_hint.filter(|r| *r == bounds),
            revision: 0,
        })
    }

    /// Builds a [`SelectionMask`] from an existing [`TiledMask`] (e.g. loaded from `.ora`).
    pub fn from_tiled_mask(mask: TiledMask, w: u32, h: u32) -> Option<Self> {
        Self::finish(mask, w, h, None)
    }

    /// Builds a [`SelectionMask`] from the R channel of a `width × height` RGBA8 buffer placed at
    /// canvas offset `(ox, oy)`, clipped to `[0..canvas_w, 0..canvas_h]`.
    pub fn from_rgba8_r_at_offset(
        ox: i32,
        oy: i32,
        width: u32,
        height: u32,
        rgba: &[u8],
        canvas_w: u32,
        canvas_h: u32,
    ) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() < expected {
            return None;
        }
        let src_rect = [
            ox,
            oy,
            ox.saturating_add(width.min(i32::MAX as u32) as i32),
            oy.saturating_add(height.min(i32::MAX as u32) as i32),
        ];
        let clip = rect_isect(src_rect, canvas_rect(canvas_w, canvas_h))?;
        let mut mask = TiledMask::with_default(0);
        for coord in tiles_in_rect(clip) {
            let Some(sub) = rect_isect(tile_rect(coord), clip) else {
                continue;
            };
            let tr = tile_rect(coord);
            let mut buf = vec![0u8; CPU_TILE_MASK_BYTES];
            for y in sub[1]..sub[3] {
                let sy = (y - oy) as usize;
                let row_dst = ((y - tr[1]) as usize) * TSU;
                for x in sub[0]..sub[2] {
                    let sx = (x - ox) as usize;
                    buf[row_dst + (x - tr[0]) as usize] = rgba[(sy * (width as usize) + sx) * 4];
                }
            }
            mask.set_tile_bytes(coord, buf);
        }
        Self::finish(mask, canvas_w, canvas_h, None)
    }

    /// Select-All: `default_value = 255`, **0 tiles**.
    pub fn select_all(w: u32, h: u32) -> Option<Self> {
        let canvas = canvas_rect(w, h);
        if canvas[2] <= 0 || canvas[3] <= 0 {
            return None;
        }
        Some(Self {
            mask: TiledMask::reveal_all(),
            bounds_px: Some(canvas),
            rect_hint: Some(canvas),
            revision: 0,
        })
    }

    #[inline]
    pub fn bounds_px(&self) -> Option<[i32; 4]> {
        self.bounds_px
    }

    #[inline]
    pub fn rect_hint(&self) -> Option<[i32; 4]> {
        self.rect_hint
    }

    #[inline]
    pub fn is_rect(&self) -> bool {
        self.rect_hint.is_some()
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Samples the selection mask into a compact straight-RGBA8 Rubylith overlay texture
    /// (`max_dim` cap on the longer edge) for Quick Mask Mode (`Q`).
    /// Unselected pixels (`s == 0`) get `[220, 32, 32, 130]`; fully selected pixels (`s == 255`)
    /// are transparent `[220, 32, 32, 0]`; feathered/AA edges smoothly interpolate alpha.
    pub fn sample_quick_mask_rgba(
        &self,
        doc_w: u32,
        doc_h: u32,
        max_dim: u32,
    ) -> (u32, u32, Vec<u8>) {
        if doc_w == 0 || doc_h == 0 || max_dim == 0 {
            return (0, 0, Vec::new());
        }
        let max_side = doc_w.max(doc_h);
        let scale = (max_side as f32 / max_dim as f32).max(1.0);
        let tw = ((doc_w as f32 / scale).round() as u32).clamp(1, max_dim);
        let th = ((doc_h as f32 / scale).round() as u32).clamp(1, max_dim);
        let mut rgba = vec![0u8; (tw as usize) * (th as usize) * 4];
        let mut rd = SelectionReader::new(self);
        let max_x = (doc_w - 1).min(i32::MAX as u32) as i32;
        let max_y = (doc_h - 1).min(i32::MAX as u32) as i32;
        let sx = doc_w as f32 / tw as f32;
        let sy = doc_h as f32 / th as f32;
        for py in 0..th {
            let cy = (((py as f32 + 0.5) * sy).floor() as i32).clamp(0, max_y);
            let row_off = (py as usize) * (tw as usize) * 4;
            for px in 0..tw {
                let cx = (((px as f32 + 0.5) * sx).floor() as i32).clamp(0, max_x);
                let s = rd.get(cx, cy);
                let unselected = 255u32 - u32::from(s);
                if unselected == 0 {
                    continue;
                }
                let alpha = ((unselected * 130 + 127) / 255) as u8;
                let off = row_off + (px as usize) * 4;
                rgba[off] = 220;
                rgba[off + 1] = 32;
                rgba[off + 2] = 32;
                rgba[off + 3] = alpha;
            }
        }
        (tw, th, rgba)
    }

    #[inline]
    pub fn mask(&self) -> &TiledMask {
        &self.mask
    }

    #[inline]
    pub fn tile_count(&self) -> usize {
        self.mask.tile_count()
    }

    pub fn alpha_at(&self, x: i32, y: i32) -> u8 {
        SelectionReader::new(self).get(x, y)
    }

    /// `true` if some allocated selection tile (or an implicit all-255 area) overlaps `rect`.
    fn may_overlap(&self, rect: [i32; 4]) -> bool {
        let Some(b) = self.bounds_px else {
            return false;
        };
        let Some(r) = rect_isect(rect, b) else {
            return false;
        };
        if self.rect_hint.is_some() || self.mask.default_value() != 0 {
            return true;
        }
        tiles_in_rect(r).any(|c| self.mask.get_tile(c).is_some())
    }

    fn raw_tile_vec(&self, c: TileCoord) -> Vec<u8> {
        match self.mask.get_tile(c) {
            Some(e) => (*e.data).clone(),
            None => vec![self.mask.default_value(); CPU_TILE_MASK_BYTES],
        }
    }

    // ───────────────────────────── rasterizers ─────────────────────────────

    /// Hard-edged rectangle clipped to the canvas, optionally feathered.
    pub fn from_rect(rect: [i32; 4], w: u32, h: u32, feather_px: f32) -> Option<Self> {
        let r = rect_isect(norm_rect(rect), canvas_rect(w, h))?;
        let mut mask = TiledMask::hide_all();
        mask.fill_rect(r[0], r[1], (r[2] - r[0]) as u32, (r[3] - r[1]) as u32, 255);
        let sel = Self::finish(mask, w, h, Some(r))?;
        if feather_px > 0.0 {
            sel.feathered(feather_px, w, h)
        } else {
            Some(sel)
        }
    }

    /// Ellipse inscribed in `rect` with 4×4 supersampled edge pixels (`anti_alias`) or hard
    /// center-sampled edges, optionally feathered.
    pub fn from_ellipse(
        rect: [i32; 4],
        w: u32,
        h: u32,
        feather_px: f32,
        anti_alias: bool,
    ) -> Option<Self> {
        let [x0, y0, x1, y1] = norm_rect(rect);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let clip = rect_isect([x0, y0, x1, y1], canvas_rect(w, h))?;
        let cx = f64::from(x0 + x1) * 0.5;
        let cy = f64::from(y0 + y1) * 0.5;
        let rx = f64::from(x1 - x0) * 0.5;
        let ry = f64::from(y1 - y0) * 0.5;
        let mut mask = TiledMask::with_default(0);
        for coord in tiles_in_rect(clip) {
            let Some(sub) = rect_isect(tile_rect(coord), clip) else {
                continue;
            };
            let tr = tile_rect(coord);
            // exact min/max of the (separable) normalized radius over the sub-rect box
            let (xmin, xmax) = axis_range(cx, f64::from(sub[0]), f64::from(sub[2]));
            let (ymin, ymax) = axis_range(cy, f64::from(sub[1]), f64::from(sub[3]));
            let fmin = (xmin / rx).powi(2) + (ymin / ry).powi(2);
            let fmax = (xmax / rx).powi(2) + (ymax / ry).powi(2);
            if fmin >= 1.0 {
                continue;
            }
            let mut buf = vec![0u8; CPU_TILE_MASK_BYTES];
            if fmax <= 1.0 {
                for y in sub[1]..sub[3] {
                    let row = ((y - tr[1]) as usize) * TSU;
                    buf[row + (sub[0] - tr[0]) as usize..row + (sub[2] - tr[0]) as usize].fill(255);
                }
            } else {
                let cols: Vec<AxisSamples> = (sub[0]..sub[2])
                    .map(|x| AxisSamples::new(cx, rx, x))
                    .collect();
                let rows: Vec<AxisSamples> = (sub[1]..sub[3])
                    .map(|y| AxisSamples::new(cy, ry, y))
                    .collect();
                for (ri, y) in (sub[1]..sub[3]).enumerate() {
                    let row = ((y - tr[1]) as usize) * TSU;
                    let r = &rows[ri];
                    for (ci, x) in (sub[0]..sub[2]).enumerate() {
                        let c = &cols[ci];
                        let v = if c.min2 + r.min2 >= 1.0 {
                            0
                        } else if c.max2 + r.max2 <= 1.0 {
                            255
                        } else if anti_alias {
                            let mut n = 0u32;
                            for sx in c.samples2 {
                                for sy in r.samples2 {
                                    if sx + sy <= 1.0 {
                                        n += 1;
                                    }
                                }
                            }
                            ((n * 255 + 8) / 16) as u8
                        } else if c.center2 + r.center2 <= 1.0 {
                            255
                        } else {
                            0
                        };
                        buf[row + (x - tr[0]) as usize] = v;
                    }
                }
            }
            mask.set_tile_bytes(coord, buf);
        }
        let sel = Self::finish(mask, w, h, None)?;
        if feather_px > 0.0 {
            sel.feathered(feather_px, w, h)
        } else {
            Some(sel)
        }
    }

    /// Scanline polygon rasterizer (even-odd rule) in canvas pixel coordinates with optional
    /// 4×4 supersampled anti-aliasing and feathering.
    pub fn from_polygon(
        points: &[[f32; 2]],
        w: u32,
        h: u32,
        feather_px: f32,
        anti_alias: bool,
    ) -> Option<Self> {
        if points.len() < 3 {
            return None;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &[x, y] in points {
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let bbox = [
            min_x.floor() as i32,
            min_y.floor() as i32,
            max_x.ceil() as i32 + 1,
            max_y.ceil() as i32 + 1,
        ];
        let clip = rect_isect(bbox, canvas_rect(w, h))?;
        let clip_w = (clip[2] - clip[0]) as usize;

        // Precompute non-horizontal edges `(y0, y1, x0, inv_slope)` with `y0 < y1`.
        let mut edges: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(points.len());
        for i in 0..points.len() {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            let dy = b[1] - a[1];
            if dy.abs() < 1e-6 {
                continue;
            }
            if a[1] < b[1] {
                edges.push((a[1], b[1], a[0], (b[0] - a[0]) / dy));
            } else {
                edges.push((b[1], a[1], b[0], (a[0] - b[0]) / -dy));
            }
        }
        if edges.is_empty() {
            return None;
        }

        let (tx0, ty0, tx1, ty1) = tile_range(clip);
        let tile_cols = (tx1 - tx0 + 1) as usize;
        let mut mask = TiledMask::with_default(0);
        let mut xs: Vec<f32> = Vec::with_capacity(edges.len());
        let mut accum: Vec<u8> = vec![0; clip_w];
        let mut row_tiles: Vec<Option<Vec<u8>>> = Vec::with_capacity(tile_cols);

        for ty in ty0..=ty1 {
            let tile_y0 = ty * TS;
            let y_start = clip[1].max(tile_y0);
            let y_end = clip[3].min(tile_y0 + TS);
            if y_start >= y_end {
                continue;
            }
            row_tiles.clear();
            row_tiles.resize_with(tile_cols, || None);

            for y in y_start..y_end {
                accum.fill(0);
                if anti_alias {
                    const SUBS: [f32; 4] = [0.125, 0.375, 0.625, 0.875];
                    for &sy_off in &SUBS {
                        let sy = y as f32 + sy_off;
                        xs.clear();
                        for &(ey0, ey1, ex0, inv_slope) in &edges {
                            if ey0 <= sy && sy < ey1 {
                                xs.push(ex0 + (sy - ey0) * inv_slope);
                            }
                        }
                        if xs.len() < 2 {
                            continue;
                        }
                        xs.sort_by(f32::total_cmp);
                        for pair in xs.as_chunks::<2>().0 {
                            let x_in = pair[0];
                            let x_out = pair[1];
                            if x_out <= clip[0] as f32 || x_in >= clip[2] as f32 {
                                continue;
                            }
                            let px0 = (x_in.floor() as i32).max(clip[0]);
                            let px1 = (x_out.ceil() as i32).min(clip[2]);
                            for px in px0..px1 {
                                let pxf = px as f32;
                                let mut hits = 0u8;
                                if pxf + 0.125 >= x_in && pxf + 0.125 < x_out {
                                    hits += 1;
                                }
                                if pxf + 0.375 >= x_in && pxf + 0.375 < x_out {
                                    hits += 1;
                                }
                                if pxf + 0.625 >= x_in && pxf + 0.625 < x_out {
                                    hits += 1;
                                }
                                if pxf + 0.875 >= x_in && pxf + 0.875 < x_out {
                                    hits += 1;
                                }
                                if hits > 0 {
                                    let idx = (px - clip[0]) as usize;
                                    accum[idx] = accum[idx].saturating_add(hits);
                                }
                            }
                        }
                    }
                } else {
                    let sy = y as f32 + 0.5;
                    xs.clear();
                    for &(ey0, ey1, ex0, inv_slope) in &edges {
                        if ey0 <= sy && sy < ey1 {
                            xs.push(ex0 + (sy - ey0) * inv_slope);
                        }
                    }
                    if xs.len() >= 2 {
                        xs.sort_by(f32::total_cmp);
                        for pair in xs.as_chunks::<2>().0 {
                            let x_in = pair[0];
                            let x_out = pair[1];
                            let px0 = ((x_in - 0.5).ceil() as i32).max(clip[0]);
                            let px1 = ((x_out - 0.5).ceil() as i32).min(clip[2]);
                            if px0 < px1 {
                                let lo = (px0 - clip[0]) as usize;
                                let hi = (px1 - clip[0]) as usize;
                                accum[lo..hi].fill(16);
                            }
                        }
                    }
                }

                let ly = (y - tile_y0) as usize;
                for (col_idx, tx) in (tx0..=tx1).enumerate() {
                    let tile_x0 = tx * TS;
                    let x_start = clip[0].max(tile_x0);
                    let x_end = clip[2].min(tile_x0 + TS);
                    if x_start >= x_end {
                        continue;
                    }
                    let lo = (x_start - clip[0]) as usize;
                    let hi = (x_end - clip[0]) as usize;
                    if !accum[lo..hi].iter().any(|&v| v > 0) {
                        continue;
                    }
                    let tb =
                        row_tiles[col_idx].get_or_insert_with(|| vec![0u8; CPU_TILE_MASK_BYTES]);
                    let dst_base = ly * TSU + (x_start - tile_x0) as usize;
                    for (k, &n) in accum[lo..hi].iter().enumerate() {
                        if n > 0 {
                            tb[dst_base + k] = ((u32::from(n) * 255 + 8) / 16) as u8;
                        }
                    }
                }
            }

            for (col_idx, maybe_buf) in row_tiles.drain(..).enumerate() {
                if let Some(buf) = maybe_buf {
                    mask.set_tile_bytes(TileCoord::new(tx0 + col_idx as i32, ty), buf);
                }
            }
        }

        let sel = Self::finish(mask, w, h, None)?;
        if feather_px > 0.0 {
            sel.feathered(feather_px, w, h)
        } else {
            Some(sel)
        }
    }

    /// Expands the selection outward by `radius_px` (circular Euclidean dilation).
    pub fn expand(&self, radius_px: u32, w: u32, h: u32) -> Option<Self> {
        let r = radius_px.min(256);
        if r == 0 {
            return Some(self.clone());
        }
        let canvas = canvas_rect(w, h);
        if let Some([x0, y0, x1, y1]) = self.rect_hint {
            let ri = r as i32;
            return Self::from_rect([x0 - ri, y0 - ri, x1 + ri, y1 + ri], w, h, 0.0);
        }
        let bounds = self.bounds_px?;
        let pad = r as i32 + 1;
        let region = rect_isect(
            [
                bounds[0].saturating_sub(pad),
                bounds[1].saturating_sub(pad),
                bounds[2].saturating_add(pad),
                bounds[3].saturating_add(pad),
            ],
            canvas,
        )?;
        let rw = (region[2] - region[0]) as usize;
        let rh = (region[3] - region[1]) as usize;
        let mut src = vec![0u8; rw * rh];
        {
            let mut rd = SelectionReader::new(self);
            for y in region[1]..region[3] {
                let row = ((y - region[1]) as usize) * rw;
                for x in region[0]..region[2] {
                    src[row + (x - region[0]) as usize] = rd.get(x, y);
                }
            }
        }
        let dist2 = euclidean_distance_sq_2d(rw, rh, |idx| src[idx] >= 128);
        let rf = r as f32;
        let max_d = rf + 0.5;
        let max_d2 = max_d * max_d;
        let mut out = vec![0u8; rw * rh];
        for i in 0..src.len() {
            let d2 = dist2[i];
            let v = if d2 <= max_d2 {
                let d = d2.sqrt();
                ((max_d - d).clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                0
            };
            out[i] = src[i].max(v);
        }
        Self::from_region_buffer(region, &out, w, h)
    }

    /// Contracts the selection inward by `radius_px` (circular Euclidean erosion).
    pub fn contract(&self, radius_px: u32, w: u32, h: u32) -> Option<Self> {
        let r = radius_px.min(256);
        if r == 0 {
            return Some(self.clone());
        }
        if let Some([x0, y0, x1, y1]) = self.rect_hint {
            let ri = r as i32;
            if x0 + ri >= x1 - ri || y0 + ri >= y1 - ri {
                return None;
            }
            return Self::from_rect([x0 + ri, y0 + ri, x1 - ri, y1 - ri], w, h, 0.0);
        }
        let bounds = self.bounds_px?;
        let bw = (bounds[2] - bounds[0]) as usize;
        let bh = (bounds[3] - bounds[1]) as usize;
        // Pad by 1 pixel all around so pixels outside `bounds` act as 0-seeds for erosion.
        let pw = bw + 2;
        let ph = bh + 2;
        let mut src = vec![0u8; pw * ph];
        {
            let mut rd = SelectionReader::new(self);
            for y in 0..bh {
                let row = (y + 1) * pw + 1;
                for x in 0..bw {
                    src[row + x] = rd.get(bounds[0] + x as i32, bounds[1] + y as i32);
                }
            }
        }
        let dist2 = euclidean_distance_sq_2d(pw, ph, |idx| src[idx] < 128);
        let rf = r as f32;
        let min_d = (rf - 0.5).max(0.0);
        let min_d2 = min_d * min_d;
        let mut out = vec![0u8; bw * bh];
        for y in 0..bh {
            for x in 0..bw {
                let pidx = (y + 1) * pw + (x + 1);
                let d2 = dist2[pidx];
                let v = if d2 <= min_d2 {
                    0
                } else {
                    let d = d2.sqrt();
                    (((d - min_d).clamp(0.0, 1.0)) * 255.0).round() as u8
                };
                out[y * bw + x] = src[pidx].min(v);
            }
        }
        Self::from_region_buffer(bounds, &out, w, h)
    }

    fn from_region_buffer(region: [i32; 4], buf: &[u8], w: u32, h: u32) -> Option<Self> {
        let rw = (region[2] - region[0]) as usize;
        let mut mask = TiledMask::with_default(0);
        for coord in tiles_in_rect(region) {
            let Some(sub) = rect_isect(tile_rect(coord), region) else {
                continue;
            };
            let tr = tile_rect(coord);
            let mut tb = vec![0u8; CPU_TILE_MASK_BYTES];
            let mut any = false;
            for y in sub[1]..sub[3] {
                let src_off = ((y - region[1]) as usize) * rw + (sub[0] - region[0]) as usize;
                let dst_off = ((y - tr[1]) as usize) * TSU + (sub[0] - tr[0]) as usize;
                let n = (sub[2] - sub[0]) as usize;
                let slice = &buf[src_off..src_off + n];
                if slice.iter().any(|&v| v != 0) {
                    any = true;
                }
                tb[dst_off..dst_off + n].copy_from_slice(slice);
            }
            if any {
                mask.set_tile_bytes(coord, tb);
            }
        }
        Self::finish(mask, w, h, None)
    }

    /// Selection from the layer's alpha channel (canvas coordinates, clipped to the canvas).
    pub fn from_layer_alpha(layer: &Layer, w: u32, h: u32) -> Option<Self> {
        let surf = layer.render_surface()?;
        let (ox, oy) = (layer.meta.offset_x, layer.meta.offset_y);
        let canvas = canvas_rect(w, h);
        let mut dest: HashSet<TileCoord> = HashSet::new();
        for &coord in surf.tiles().keys() {
            if let Some(r) = rect_isect(shift_rect(tile_rect(coord), ox, oy), canvas) {
                dest.extend(tiles_in_rect(r));
            }
        }
        let mut mask = TiledMask::with_default(0);
        for coord in dest {
            let Some(sub) = rect_isect(tile_rect(coord), canvas) else {
                continue;
            };
            let tr = tile_rect(coord);
            let mut buf = vec![0u8; CPU_TILE_MASK_BYTES];
            for y in sub[1]..sub[3] {
                let row = ((y - tr[1]) as usize) * TSU;
                for x in sub[0]..sub[2] {
                    buf[row + (x - tr[0]) as usize] = surf
                        .get_pixel(i64::from(x) - i64::from(ox), i64::from(y) - i64::from(oy))[3];
                }
            }
            mask.set_tile_bytes(coord, buf);
        }
        Self::finish(mask, w, h, None)
    }

    /// Selection from a layer's alpha mask (canvas coordinates, clipped to the canvas).
    pub fn from_layer_mask(
        mask: &TiledMask,
        off_x: i32,
        off_y: i32,
        canvas_w: u32,
        canvas_h: u32,
    ) -> Option<Self> {
        let canvas = canvas_rect(canvas_w, canvas_h);
        if canvas[2] <= 0 || canvas[3] <= 0 {
            return None;
        }
        let default_v = mask.default_value();
        if mask.tile_count() == 0 {
            return match default_v {
                0 => None,
                255 => Self::select_all(canvas_w, canvas_h),
                v => Self::finish(TiledMask::with_default(v), canvas_w, canvas_h, None),
            };
        }
        let mut dest: HashSet<TileCoord> = HashSet::new();
        for &coord in mask.tiles().keys() {
            if let Some(r) = rect_isect(shift_rect(tile_rect(coord), off_x, off_y), canvas) {
                dest.extend(tiles_in_rect(r));
            }
        }
        let mut out = TiledMask::with_default(default_v);
        for coord in dest {
            let Some(sub) = rect_isect(tile_rect(coord), canvas) else {
                continue;
            };
            let tr = tile_rect(coord);
            let mut buf = vec![default_v; CPU_TILE_MASK_BYTES];
            for y in sub[1]..sub[3] {
                let row = ((y - tr[1]) as usize) * TSU;
                for x in sub[0]..sub[2] {
                    buf[row + (x - tr[0]) as usize] = mask.get_alpha(
                        i64::from(x) - i64::from(off_x),
                        i64::from(y) - i64::from(off_y),
                    );
                }
            }
            out.set_tile_bytes(coord, buf);
        }
        Self::finish(out, canvas_w, canvas_h, None)
    }

    // ───────────────────────────── boolean ops ─────────────────────────────

    /// Combines `shape` into `base` according to `mode`. Returns `None` when the result is empty.
    pub fn combine(
        base: Option<&SelectionMask>,
        shape: SelectionMask,
        mode: SelectionMode,
        w: u32,
        h: u32,
    ) -> Option<SelectionMask> {
        let Some(base) = base else {
            return match mode {
                SelectionMode::Subtract => None,
                _ => Some(shape),
            };
        };
        match mode {
            SelectionMode::Replace => Some(shape),
            SelectionMode::Add => {
                if base.rect_hint == Some(canvas_rect(w, h)) {
                    return Some(base.clone());
                }
                let mut mask = base.mask.clone();
                for (&coord, se) in shape.mask.tiles() {
                    let mut buf = base.raw_tile_vec(coord);
                    for (a, &b) in buf.iter_mut().zip(se.data.iter()) {
                        *a = (*a).max(b);
                    }
                    mask.set_tile_bytes(coord, buf);
                }
                Self::finish(mask, w, h, None)
            }
            SelectionMode::Subtract => {
                let mut mask = base.mask.clone();
                for (&coord, se) in shape.mask.tiles() {
                    let mut buf = base.raw_tile_vec(coord);
                    for (a, &b) in buf.iter_mut().zip(se.data.iter()) {
                        *a = ((u32::from(*a) * (255 - u32::from(b)) + 127) / 255) as u8;
                    }
                    mask.set_tile_bytes(coord, buf);
                }
                Self::finish(mask, w, h, None)
            }
            SelectionMode::Intersect => {
                let mut mask = TiledMask::with_default(0);
                for (&coord, se) in shape.mask.tiles() {
                    if base.mask.get_tile(coord).is_none() && base.mask.default_value() == 0 {
                        continue;
                    }
                    let mut buf = base.raw_tile_vec(coord);
                    for (a, &b) in buf.iter_mut().zip(se.data.iter()) {
                        *a = (*a).min(b);
                    }
                    mask.set_tile_bytes(coord, buf);
                }
                let hint = match (base.rect_hint, shape.rect_hint) {
                    (Some(a), Some(b)) => rect_isect(a, b),
                    _ => None,
                };
                Self::finish(mask, w, h, hint)
            }
        }
    }

    /// `255 - alpha` inside the canvas. `None` when the inverse is empty.
    pub fn inverted(&self, w: u32, h: u32) -> Option<SelectionMask> {
        let canvas = canvas_rect(w, h);
        if self.rect_hint == Some(canvas) {
            return None;
        }
        let new_default = 255 - self.mask.default_value();
        let mut mask = TiledMask::with_default(new_default);
        for (&coord, e) in self.mask.tiles() {
            let mut buf: Vec<u8> = e.data.iter().map(|&v| 255 - v).collect();
            if new_default == 0 {
                let tr = tile_rect(coord);
                for y in 0..TSU {
                    for x in 0..TSU {
                        let (cx, cy) = (tr[0] + x as i32, tr[1] + y as i32);
                        if cx >= canvas[2] || cy >= canvas[3] || cx < 0 || cy < 0 {
                            buf[y * TSU + x] = 0;
                        }
                    }
                }
            }
            mask.set_tile_bytes(coord, buf);
        }
        Self::finish(mask, w, h, None)
    }

    /// Moves the outline by `(dx, dy)` (pixels pushed outside the canvas are dropped).
    pub fn offset(&self, dx: i32, dy: i32, w: u32, h: u32) -> Option<SelectionMask> {
        let dx = dx.clamp(-MAX_OFFSET, MAX_OFFSET);
        let dy = dy.clamp(-MAX_OFFSET, MAX_OFFSET);
        if let Some(r) = self.rect_hint {
            return Self::from_rect(shift_rect(r, dx, dy), w, h, 0.0);
        }
        let canvas = canvas_rect(w, h);
        let mut dest: HashSet<TileCoord> = HashSet::new();
        if self.mask.default_value() != 0 {
            dest.extend(tiles_in_rect(canvas));
        } else {
            for &coord in self.mask.tiles().keys() {
                if let Some(r) = rect_isect(shift_rect(tile_rect(coord), dx, dy), canvas) {
                    dest.extend(tiles_in_rect(r));
                }
            }
        }
        let mut rd = SelectionReader::new(self);
        let mut mask = TiledMask::with_default(0);
        for coord in dest {
            let Some(sub) = rect_isect(tile_rect(coord), canvas) else {
                continue;
            };
            let tr = tile_rect(coord);
            let mut buf = vec![0u8; CPU_TILE_MASK_BYTES];
            for y in sub[1]..sub[3] {
                let row = ((y - tr[1]) as usize) * TSU;
                for x in sub[0]..sub[2] {
                    buf[row + (x - tr[0]) as usize] =
                        rd.get(x.wrapping_sub(dx), y.wrapping_sub(dy));
                }
            }
            mask.set_tile_bytes(coord, buf);
        }
        Self::finish(mask, w, h, None)
    }

    /// Gaussian-like feather (3× box blur, `sigma = radius / 2`), edge-replicating at canvas borders.
    pub fn feathered(&self, radius_px: f32, w: u32, h: u32) -> Option<SelectionMask> {
        let canvas = canvas_rect(w, h);
        if radius_px <= 0.0 || self.rect_hint == Some(canvas) {
            return Some(self.clone());
        }
        let bounds = self.bounds_px?;
        let radii = box_radii(f64::from(radius_px) * 0.5);
        let pad: i32 = radii.iter().sum::<usize>() as i32 + 1;
        let region = rect_isect(
            [
                bounds[0].saturating_sub(pad),
                bounds[1].saturating_sub(pad),
                bounds[2].saturating_add(pad),
                bounds[3].saturating_add(pad),
            ],
            canvas,
        )?;
        let rw = (region[2] - region[0]) as usize;
        let rh = (region[3] - region[1]) as usize;
        let mut buf = vec![0u8; rw * rh];
        {
            let mut rd = SelectionReader::new(self);
            for y in region[1]..region[3] {
                let row = ((y - region[1]) as usize) * rw;
                for x in region[0]..region[2] {
                    buf[row + (x - region[0]) as usize] = rd.get(x, y);
                }
            }
        }
        let mut tmp = vec![0u8; buf.len()];
        for &r in &radii {
            box_blur_h(&buf, &mut tmp, rw, rh, r);
            box_blur_v(&tmp, &mut buf, rw, rh, r);
        }
        let mut mask = TiledMask::with_default(0);
        for coord in tiles_in_rect(region) {
            let Some(sub) = rect_isect(tile_rect(coord), region) else {
                continue;
            };
            let tr = tile_rect(coord);
            let mut tb = vec![0u8; CPU_TILE_MASK_BYTES];
            for y in sub[1]..sub[3] {
                let src = ((y - region[1]) as usize) * rw + (sub[0] - region[0]) as usize;
                let dst = ((y - tr[1]) as usize) * TSU + (sub[0] - tr[0]) as usize;
                let n = (sub[2] - sub[0]) as usize;
                tb[dst..dst + n].copy_from_slice(&buf[src..src + n]);
            }
            mask.set_tile_bytes(coord, tb);
        }
        Self::finish(mask, w, h, None)
    }

    /// Converts the selection into a layer-mask `TiledMask` whose coordinates are
    /// `canvas - (mask_offset_x, mask_offset_y)`.
    pub fn to_layer_mask(&self, mask_offset_x: i32, mask_offset_y: i32) -> TiledMask {
        let mut out = TiledMask::with_default(self.mask.default_value());
        let mut dest: HashSet<TileCoord> = HashSet::new();
        for &coord in self.mask.tiles().keys() {
            dest.extend(tiles_in_rect(shift_rect(
                tile_rect(coord),
                -mask_offset_x,
                -mask_offset_y,
            )));
        }
        let mut rd = SelectionReader::new(self);
        for coord in dest {
            let tr = tile_rect(coord);
            let mut buf = vec![0u8; CPU_TILE_MASK_BYTES];
            for y in 0..TSU {
                for x in 0..TSU {
                    buf[y * TSU + x] = rd.get(
                        (tr[0] + x as i32).wrapping_add(mask_offset_x),
                        (tr[1] + y as i32).wrapping_add(mask_offset_y),
                    );
                }
            }
            out.set_tile_bytes(coord, buf);
        }
        out
    }

    /// Converts the selection into an inverted layer-mask `TiledMask` (`default_value = 255`,
    /// selected pixels = `255 - sel_alpha`, so the selected area is hidden and outside is revealed).
    pub fn to_inverted_layer_mask(
        &self,
        off_x: i32,
        off_y: i32,
        canvas_w: u32,
        canvas_h: u32,
    ) -> TiledMask {
        let mut out = TiledMask::reveal_all();
        let Some(bounds) = self
            .bounds_px
            .and_then(|b| rect_isect(b, canvas_rect(canvas_w, canvas_h)))
        else {
            return out;
        };
        let local_bounds = shift_rect(bounds, -off_x, -off_y);
        let mut dest: HashSet<TileCoord> = HashSet::new();
        if self.mask.default_value() == 0 && self.rect_hint.is_none() {
            for &coord in self.mask.tiles().keys() {
                if let Some(r) =
                    rect_isect(shift_rect(tile_rect(coord), -off_x, -off_y), local_bounds)
                {
                    dest.extend(tiles_in_rect(r));
                }
            }
        } else {
            dest.extend(tiles_in_rect(local_bounds));
        }
        let mut rd = SelectionReader::new(self);
        for coord in dest {
            let tr = tile_rect(coord);
            let mut buf = vec![255u8; CPU_TILE_MASK_BYTES];
            for y in 0..TSU {
                let cy = (tr[1] + y as i32).wrapping_add(off_y);
                let row = y * TSU;
                for x in 0..TSU {
                    let cx = (tr[0] + x as i32).wrapping_add(off_x);
                    buf[row + x] = 255 - rd.get(cx, cy);
                }
            }
            out.set_tile_bytes(coord, buf);
        }
        out
    }

    // ───────────────────────────── contours ─────────────────────────────

    /// Marching-ants outline: 4 exact edges for hard rectangles, otherwise Marching Squares at
    /// `alpha >= 128` (sub-pixel interpolated, so feathered / AA masks give smooth outlines).
    /// Only blocks near allocated tiles / bounds are scanned (uniform interiors are skipped).
    pub fn extract_selection_contours(&self, canvas_w: u32, canvas_h: u32) -> ContourSegments {
        let Some(bounds) = self.bounds_px else {
            return Vec::new();
        };
        if let Some([x0, y0, x1, y1]) = self.rect_hint {
            let (x0, y0, x1, y1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
            return vec![
                ([x0, y0], [x1, y0]),
                ([x1, y0], [x1, y1]),
                ([x1, y1], [x0, y1]),
                ([x0, y1], [x0, y0]),
            ];
        }
        let _ = (canvas_w, canvas_h);
        // Cell `i` spans samples `i..=i+1`; block `b` owns cells `[b*256-1, b*256+254]`.
        let blk = |c: i32| (c + 1).div_euclid(TS);
        let mut blocks: HashSet<(i32, i32)> = HashSet::new();
        for &c in self.mask.tiles().keys() {
            for dy in 0..=1 {
                for dx in 0..=1 {
                    blocks.insert((c.tx + dx, c.ty + dy));
                }
            }
        }
        if self.mask.default_value() != 0 {
            let (bx0, by0, bx1, by1) = (
                blk(bounds[0] - 1),
                blk(bounds[1] - 1),
                blk(bounds[2]),
                blk(bounds[3]),
            );
            for by in by0..=by1 {
                for bx in bx0..=bx1 {
                    if bx == bx0 || bx == bx1 || by == by0 || by == by1 {
                        blocks.insert((bx, by));
                    }
                }
            }
        }
        let mut rd = SelectionReader::new(self);
        let mut out: ContourSegments = Vec::new();
        let (cx_lo, cy_lo, cx_hi, cy_hi) = (bounds[0] - 1, bounds[1] - 1, bounds[2], bounds[3]);
        let mut sorted: Vec<(i32, i32)> = blocks.into_iter().collect();
        sorted.sort_unstable();
        for (bx, by) in sorted {
            let i0 = (bx * TS - 1).max(cx_lo);
            let i1 = (bx * TS + TS - 2).min(cx_hi);
            let j0 = (by * TS - 1).max(cy_lo);
            let j1 = (by * TS + TS - 2).min(cy_hi);
            if i0 > i1 || j0 > j1 {
                continue;
            }
            let n = (i1 - i0 + 2) as usize;
            let mut row_a: Vec<u8> = (0..n).map(|k| rd.get(i0 + k as i32, j0)).collect();
            let mut row_b: Vec<u8> = vec![0; n];
            for j in j0..=j1 {
                for (k, v) in row_b.iter_mut().enumerate() {
                    *v = rd.get(i0 + k as i32, j + 1);
                }
                for i in i0..=i1 {
                    let k = (i - i0) as usize;
                    march_cell(
                        i,
                        j,
                        [row_a[k], row_a[k + 1], row_b[k + 1], row_b[k]],
                        &mut out,
                    );
                }
                std::mem::swap(&mut row_a, &mut row_b);
            }
        }
        out
    }
}

/// Exact `(min, max)` distance from `c` to the interval `[a, b]`.
fn axis_range(c: f64, a: f64, b: f64) -> (f64, f64) {
    let min = if c < a {
        a - c
    } else if c > b {
        c - b
    } else {
        0.0
    };
    (min, (c - a).abs().max((c - b).abs()))
}

struct AxisSamples {
    min2: f64,
    max2: f64,
    center2: f64,
    samples2: [f64; 4],
}

impl AxisSamples {
    fn new(c: f64, r: f64, p: i32) -> Self {
        let (mn, mx) = axis_range(c, f64::from(p), f64::from(p) + 1.0);
        let n = |v: f64| ((v - c) / r).powi(2);
        let pf = f64::from(p);
        Self {
            min2: (mn / r).powi(2),
            max2: (mx / r).powi(2),
            center2: n(pf + 0.5),
            samples2: [n(pf + 0.125), n(pf + 0.375), n(pf + 0.625), n(pf + 0.875)],
        }
    }
}

fn box_radii(sigma: f64) -> [usize; 3] {
    let sigma = sigma.max(0.3);
    let n = 3.0f64;
    let w_ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i64;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wl = wl.max(1);
    let wu = wl + 2;
    let m = ((12.0 * sigma * sigma - (n * (wl * wl) as f64) - 4.0 * n * wl as f64 - 3.0 * n)
        / (-4.0 * wl as f64 - 4.0))
        .round() as i64;
    let mut out = [0usize; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let size = if (i as i64) < m { wl } else { wu };
        *o = ((size - 1) / 2).max(0) as usize;
    }
    out
}

fn box_blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if r == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let size = (2 * r + 1) as i64;
    let at = |row: &[u8], i: i64| i64::from(row[i.clamp(0, w as i64 - 1) as usize]);
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out = &mut dst[y * w..(y + 1) * w];
        let mut sum: i64 = (-(r as i64)..=r as i64).map(|i| at(row, i)).sum();
        for x in 0..w as i64 {
            out[x as usize] = ((sum + size / 2) / size) as u8;
            sum += at(row, x + r as i64 + 1) - at(row, x - r as i64);
        }
    }
}

fn box_blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if r == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let size = (2 * r + 1) as i32;
    let row_of = |y: i64| y.clamp(0, h as i64 - 1) as usize;
    let mut acc = vec![0i32; w];
    for j in -(r as i64)..=r as i64 {
        let row = &src[row_of(j) * w..row_of(j) * w + w];
        for (a, &v) in acc.iter_mut().zip(row) {
            *a += i32::from(v);
        }
    }
    for y in 0..h as i64 {
        let out = &mut dst[y as usize * w..(y as usize + 1) * w];
        for (o, &a) in out.iter_mut().zip(&acc) {
            *o = ((a + size / 2) / size) as u8;
        }
        let add = &src[row_of(y + r as i64 + 1) * w..row_of(y + r as i64 + 1) * w + w];
        let sub = &src[row_of(y - r as i64) * w..row_of(y - r as i64) * w + w];
        for ((a, &p), &m) in acc.iter_mut().zip(add).zip(sub) {
            *a += i32::from(p) - i32::from(m);
        }
    }
}

/// One Marching Squares cell with corners `[tl, tr, br, bl]` sampled at pixel centers.
fn march_cell(i: i32, j: i32, v: [u8; 4], out: &mut ContourSegments) {
    let inside = |a: u8| a >= 128;
    let case = (u8::from(inside(v[0])) << 3)
        | (u8::from(inside(v[1])) << 2)
        | (u8::from(inside(v[2])) << 1)
        | u8::from(inside(v[3]));
    if case == 0 || case == 15 {
        return;
    }
    let (fx, fy) = (i as f32 + 0.5, j as f32 + 0.5);
    let t = |a: u8, b: u8| -> f32 {
        let (a, b) = (f32::from(a), f32::from(b));
        if (b - a).abs() < f32::EPSILON {
            0.5
        } else {
            ((127.5 - a) / (b - a)).clamp(0.0, 1.0)
        }
    };
    let top = [fx + t(v[0], v[1]), fy];
    let right = [fx + 1.0, fy + t(v[1], v[2])];
    let bottom = [fx + t(v[3], v[2]), fy + 1.0];
    let left = [fx, fy + t(v[0], v[3])];
    let avg = (u32::from(v[0]) + u32::from(v[1]) + u32::from(v[2]) + u32::from(v[3])) / 4;
    let center_in = avg >= 128;
    match case {
        1 | 14 => out.push((left, bottom)),
        2 | 13 => out.push((bottom, right)),
        3 | 12 => out.push((left, right)),
        4 | 11 => out.push((top, right)),
        6 | 9 => out.push((top, bottom)),
        7 | 8 => out.push((top, left)),
        5 => {
            if center_in {
                out.push((top, left));
                out.push((bottom, right));
            } else {
                out.push((top, right));
                out.push((left, bottom));
            }
        }
        10 => {
            if center_in {
                out.push((top, right));
                out.push((left, bottom));
            } else {
                out.push((top, left));
                out.push((bottom, right));
            }
        }
        _ => {}
    }
}

/// Felzenszwalb-Huttenlocher linear-time 1D squared distance transform (`O(n)`).
fn edt_1d(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        let fq = f[q];
        if fq >= 1e18 {
            continue;
        }
        loop {
            let vk = v[k];
            let s = ((fq + (q * q) as f32) - (f[vk] + (vk * vk) as f32))
                / (2.0 * (q as f32 - vk as f32));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }
    let mut k = 0usize;
    for (q, dq) in d.iter_mut().enumerate().take(n) {
        let qf = q as f32;
        while z[k + 1] < qf {
            k += 1;
        }
        let dx = qf - v[k] as f32;
        *dq = dx * dx + f[v[k]];
    }
}

/// 2D exact squared Euclidean distance transform (`O(w * h)`).
fn euclidean_distance_sq_2d(w: usize, h: usize, is_seed: impl Fn(usize) -> bool) -> Vec<f32> {
    const INF: f32 = 1e20;
    let mut tmp = vec![INF; w * h];
    let max_dim = w.max(h);
    let mut f = vec![INF; max_dim];
    let mut d = vec![INF; max_dim];
    let mut v = vec![0usize; max_dim];
    let mut z = vec![0.0f32; max_dim + 1];

    // Pass 1: columns
    for x in 0..w {
        for (y, fy) in f.iter_mut().enumerate().take(h) {
            *fy = if is_seed(y * w + x) { 0.0 } else { INF };
        }
        edt_1d(&f[..h], &mut d[..h], &mut v[..h], &mut z[..=h]);
        for y in 0..h {
            tmp[y * w + x] = d[y];
        }
    }
    // Pass 2: rows
    let mut out = vec![INF; w * h];
    for y in 0..h {
        let row = &tmp[y * w..(y + 1) * w];
        edt_1d(row, &mut out[y * w..(y + 1) * w], &mut v[..w], &mut z[..=w]);
    }
    out
}

// ─────────────────────────────── Magic Wand & Magnetic Lasso ───────────────────────────────

enum WandSource<'a> {
    Layer {
        surf: &'a TiledSurface,
        ox: i32,
        oy: i32,
    },
    Composite {
        layers: &'a [Layer],
        canvas_bg: Option<[u8; 3]>,
        tile_cache: HashMap<TileCoord, Vec<u8>>,
    },
}

impl<'a> WandSource<'a> {
    fn from_document(
        doc: &'a EditorDocument,
        sample_all_layers: bool,
    ) -> Result<Self, (&'static str, String)> {
        if sample_all_layers {
            let bg = doc.effective_background();
            Ok(Self::Composite {
                layers: &doc.layers,
                canvas_bg: bg,
                tile_cache: HashMap::new(),
            })
        } else {
            let idx = doc.active_layer_index()?;
            let layer = &doc.layers[idx];
            let Some(surf) = layer.raster_surface() else {
                return Err((
                    "unsupported_layer_kind",
                    format!("layer '{}' is not a raster layer", layer.meta.name),
                ));
            };
            Ok(Self::Layer {
                surf,
                ox: layer.meta.offset_x,
                oy: layer.meta.offset_y,
            })
        }
    }

    #[inline]
    fn get_pixel(&mut self, x: i32, y: i32) -> [u8; 4] {
        match self {
            Self::Layer { surf, ox, oy } => {
                surf.get_pixel(i64::from(x) - i64::from(*ox), i64::from(y) - i64::from(*oy))
            }
            Self::Composite {
                layers,
                canvas_bg,
                tile_cache,
            } => {
                let (coord, lx, ly) = pixel_to_tile(i64::from(x), i64::from(y));
                let buf = tile_cache.entry(coord).or_insert_with(|| {
                    let mut b = vec![0u8; CPU_TILE_RGBA_BYTES];
                    composite_rect_layers(
                        layers,
                        *canvas_bg,
                        coord.tx * TS,
                        coord.ty * TS,
                        CPU_TILE_SIZE,
                        CPU_TILE_SIZE,
                        &mut b,
                    );
                    b
                });
                let off = (ly * TSU + lx) * 4;
                [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
            }
        }
    }
}

#[inline]
fn magic_wand_color_dist(a: [u8; 4], b: [u8; 4]) -> u8 {
    if a[3] == 0 && b[3] == 0 {
        return 0;
    }
    a[0].abs_diff(b[0])
        .max(a[1].abs_diff(b[1]))
        .max(a[2].abs_diff(b[2]))
        .max(a[3].abs_diff(b[3]))
}

/// Builds a [`SelectionMask`] via Magic Wand color-tolerance flood fill or global scan.
pub fn select_magic_wand_mask(
    doc: &EditorDocument,
    seed_px: [i32; 2],
    tolerance: u8,
    contiguous: bool,
    sample_all_layers: bool,
    anti_alias: bool,
    feather_px: f32,
) -> Result<Option<SelectionMask>, (&'static str, String)> {
    let w = doc.canvas_width;
    let h = doc.canvas_height;
    let canvas = canvas_rect(w, h);
    let [sx, sy] = seed_px;
    if sx < canvas[0] || sx >= canvas[2] || sy < canvas[1] || sy >= canvas[3] {
        return Ok(None);
    }

    let mut source = WandSource::from_document(doc, sample_all_layers)?;
    let seed = source.get_pixel(sx, sy);

    let mut tile_masks: HashMap<TileCoord, Vec<u8>> = HashMap::new();
    let mut border_candidates: Vec<(i32, i32)> = Vec::new();

    if contiguous {
        // Tile-based visited map (0 = unvisited, 1 = visited).
        let mut visited: HashMap<TileCoord, Vec<u8>> = HashMap::new();
        let mut queue: VecDeque<(i32, i32)> = VecDeque::new();
        {
            let (c, lx, ly) = pixel_to_tile(i64::from(sx), i64::from(sy));
            let vbuf = visited
                .entry(c)
                .or_insert_with(|| vec![0u8; CPU_TILE_MASK_BYTES]);
            vbuf[ly * TSU + lx] = 1;
            let mbuf = tile_masks
                .entry(c)
                .or_insert_with(|| vec![0u8; CPU_TILE_MASK_BYTES]);
            mbuf[ly * TSU + lx] = 255;
        }
        queue.push_back((sx, sy));

        while let Some((cx, cy)) = queue.pop_front() {
            for (nx, ny) in [(cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)] {
                if nx < canvas[0] || nx >= canvas[2] || ny < canvas[1] || ny >= canvas[3] {
                    continue;
                }
                let (c, lx, ly) = pixel_to_tile(i64::from(nx), i64::from(ny));
                let idx = ly * TSU + lx;
                let vbuf = visited
                    .entry(c)
                    .or_insert_with(|| vec![0u8; CPU_TILE_MASK_BYTES]);
                if vbuf[idx] != 0 {
                    continue;
                }
                vbuf[idx] = 1;
                let dist = magic_wand_color_dist(source.get_pixel(nx, ny), seed);
                if dist <= tolerance {
                    let mbuf = tile_masks
                        .entry(c)
                        .or_insert_with(|| vec![0u8; CPU_TILE_MASK_BYTES]);
                    mbuf[idx] = 255;
                    queue.push_back((nx, ny));
                } else if anti_alias && dist <= tolerance.saturating_add(16) {
                    border_candidates.push((nx, ny));
                }
            }
        }
    } else {
        // Non-contiguous: scan all canvas tiles (fast-path skip empty tiles when active layer & seed opaque).
        let skip_empty_layer_tiles = !sample_all_layers && seed[3] > tolerance;
        for coord in tiles_in_rect(canvas) {
            let Some(sub) = rect_isect(tile_rect(coord), canvas) else {
                continue;
            };
            if skip_empty_layer_tiles && let WandSource::Layer { surf, ox, oy } = &source {
                let local = shift_rect(sub, -*ox, -*oy);
                let any_src = tiles_in_rect(local).any(|lc| surf.get_tile(lc).is_some());
                if !any_src {
                    continue;
                }
            }
            let tr = tile_rect(coord);
            let mut buf = vec![0u8; CPU_TILE_MASK_BYTES];
            let mut any = false;
            for y in sub[1]..sub[3] {
                let row = ((y - tr[1]) as usize) * TSU;
                for x in sub[0]..sub[2] {
                    let dist = magic_wand_color_dist(source.get_pixel(x, y), seed);
                    if dist <= tolerance {
                        buf[row + (x - tr[0]) as usize] = 255;
                        any = true;
                    } else if anti_alias && dist <= tolerance.saturating_add(16) {
                        border_candidates.push((x, y));
                    }
                }
            }
            if any {
                tile_masks.insert(coord, buf);
            }
        }
    }

    if anti_alias && !border_candidates.is_empty() {
        let aa_band = 16.0f32;
        for (bx, by) in border_candidates {
            // Only soften pixels directly adjacent to a selected pixel.
            let mut touches_selected = false;
            for (nx, ny) in [(bx - 1, by), (bx + 1, by), (bx, by - 1), (bx, by + 1)] {
                let (nc, nlx, nly) = pixel_to_tile(i64::from(nx), i64::from(ny));
                if tile_masks
                    .get(&nc)
                    .is_some_and(|b| b[nly * TSU + nlx] == 255)
                {
                    touches_selected = true;
                    break;
                }
            }
            if !touches_selected {
                continue;
            }
            let dist = magic_wand_color_dist(source.get_pixel(bx, by), seed);
            let excess = f32::from(dist.saturating_sub(tolerance));
            if excess > 0.0 && excess < aa_band {
                let alpha = ((1.0 - excess / aa_band) * 192.0).round().clamp(1.0, 254.0) as u8;
                let (c, lx, ly) = pixel_to_tile(i64::from(bx), i64::from(by));
                let mbuf = tile_masks
                    .entry(c)
                    .or_insert_with(|| vec![0u8; CPU_TILE_MASK_BYTES]);
                let idx = ly * TSU + lx;
                mbuf[idx] = mbuf[idx].max(alpha);
            }
        }
    }

    let mut mask = TiledMask::with_default(0);
    for (coord, buf) in tile_masks {
        mask.set_tile_bytes(coord, buf);
    }
    let Some(sel) = SelectionMask::finish(mask, w, h, None) else {
        return Ok(None);
    };
    if feather_px > 0.0 {
        Ok(sel.feathered(feather_px, w, h))
    } else {
        Ok(Some(sel))
    }
}

#[derive(Copy, Clone)]
struct DijkstraNode {
    cost: f32,
    idx: usize,
}

impl PartialEq for DijkstraNode {
    fn eq(&self, other: &Self) -> bool {
        self.idx == other.idx && self.cost.to_bits() == other.cost.to_bits()
    }
}
impl Eq for DijkstraNode {}

impl Ord for DijkstraNode {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}
impl PartialOrd for DijkstraNode {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

/// Magnetic Lasso local edge-snapping (Intelligent Scissors): runs Sobel gradient + Dijkstra
/// shortest path inside a bounded local window around `[from_px, to_px]`, returning simplified
/// canvas-pixel waypoints from `from_px` to `to_px`.
pub fn snap_magnetic_segment(
    doc: &EditorDocument,
    from_px: [f32; 2],
    to_px: [f32; 2],
    width_px: u32,
    contrast_pct: u8,
    sample_all_layers: bool,
) -> Vec<[f32; 2]> {
    let dx_seg = to_px[0] - from_px[0];
    let dy_seg = to_px[1] - from_px[1];
    let seg_len = (dx_seg * dx_seg + dy_seg * dy_seg).sqrt();
    if !seg_len.is_finite() || seg_len < 3.0 {
        return vec![from_px, to_px];
    }

    let canvas = canvas_rect(doc.canvas_width, doc.canvas_height);
    let margin = width_px.clamp(2, 40) as i32;
    let raw_win = [
        from_px[0].min(to_px[0]).floor() as i32 - margin,
        from_px[1].min(to_px[1]).floor() as i32 - margin,
        from_px[0].max(to_px[0]).ceil() as i32 + margin + 1,
        from_px[1].max(to_px[1]).ceil() as i32 + margin + 1,
    ];
    let Some(win) = rect_isect(raw_win, canvas) else {
        return vec![from_px, to_px];
    };
    let win_w = (win[2] - win[0]) as usize;
    let win_h = (win[3] - win[1]) as usize;
    if win_w < 3 || win_h < 3 {
        return vec![from_px, to_px];
    }

    // Keep Dijkstra grid bounded to ~160×160 nodes so interactive mouse move stays < 1.5 ms even on 16K.
    let step = ((win_w.max(win_h) as f32) / 160.0).ceil().max(1.0) as usize;
    let gw = win_w.div_ceil(step);
    let gh = win_h.div_ceil(step);
    if gw < 2 || gh < 2 {
        return vec![from_px, to_px];
    }

    let Ok(mut source) = WandSource::from_document(doc, sample_all_layers) else {
        return vec![from_px, to_px];
    };

    // Sample luminance grid (premultiplied by alpha so transparent-to-opaque edges have strong gradients).
    let mut luma = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        let py = (win[1] + (gy * step) as i32).min(win[3] - 1);
        for gx in 0..gw {
            let px = (win[0] + (gx * step) as i32).min(win[2] - 1);
            let rgba = source.get_pixel(px, py);
            let a = f32::from(rgba[3]) / 255.0;
            let y_val = (0.299 * f32::from(rgba[0])
                + 0.587 * f32::from(rgba[1])
                + 0.114 * f32::from(rgba[2]))
                / 255.0;
            // Combine luminance and alpha so both color edges and silhouette edges attract the lasso.
            luma[gy * gw + gx] = y_val * a + 0.5 * a;
        }
    }

    // Compute normalized Sobel gradient magnitude.
    let mut grad = vec![0.0f32; gw * gh];
    let mut max_g = 0.0f32;
    for gy in 1..gh - 1 {
        for gx in 1..gw - 1 {
            let tl = luma[(gy - 1) * gw + (gx - 1)];
            let tc = luma[(gy - 1) * gw + gx];
            let tr = luma[(gy - 1) * gw + (gx + 1)];
            let ml = luma[gy * gw + (gx - 1)];
            let mr = luma[gy * gw + (gx + 1)];
            let bl = luma[(gy + 1) * gw + (gx - 1)];
            let bc = luma[(gy + 1) * gw + gx];
            let br = luma[(gy + 1) * gw + (gx + 1)];
            let gx_v = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
            let gy_v = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);
            let mag = (gx_v * gx_v + gy_v * gy_v).sqrt();
            grad[gy * gw + gx] = mag;
            if mag > max_g {
                max_g = mag;
            }
        }
    }
    if max_g < 1e-4 {
        return vec![from_px, to_px];
    }

    let min_contrast = (f32::from(contrast_pct.clamp(1, 100)) / 100.0) * 0.18;
    let to_grid = |p: [f32; 2]| -> (usize, usize) {
        let gx = (((p[0] - win[0] as f32) / step as f32).round() as isize)
            .clamp(0, (gw - 1) as isize) as usize;
        let gy = (((p[1] - win[1] as f32) / step as f32).round() as isize)
            .clamp(0, (gh - 1) as isize) as usize;
        (gx, gy)
    };
    let (sx, sy) = to_grid(from_px);
    let (ex, ey) = to_grid(to_px);
    if sx == ex && sy == ey {
        return vec![from_px, to_px];
    }

    let start_idx = sy * gw + sx;
    let end_idx = ey * gw + ex;
    let n = gw * gh;
    let mut dist = vec![f32::INFINITY; n];
    let mut prev = vec![usize::MAX; n];
    let mut heap = BinaryHeap::new();
    dist[start_idx] = 0.0;
    heap.push(DijkstraNode {
        cost: 0.0,
        idx: start_idx,
    });

    // Unit normal of straight segment `from -> to` for gentle corridor bias.
    let inv_len = 1.0 / seg_len;
    let nx_line = -dy_seg * inv_len;
    let ny_line = dx_seg * inv_len;
    let width_f = margin as f32;

    const DIRS: [(isize, isize, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, std::f32::consts::SQRT_2),
        (1, -1, std::f32::consts::SQRT_2),
        (-1, 1, std::f32::consts::SQRT_2),
        (1, 1, std::f32::consts::SQRT_2),
    ];

    while let Some(DijkstraNode { cost, idx }) = heap.pop() {
        if idx == end_idx {
            break;
        }
        if cost > dist[idx] {
            continue;
        }
        let cx = (idx % gw) as isize;
        let cy = (idx / gw) as isize;
        for &(ddx, ddy, base_d) in &DIRS {
            let nx = cx + ddx;
            let ny = cy + ddy;
            if nx < 0 || nx >= gw as isize || ny < 0 || ny >= gh as isize {
                continue;
            }
            let nidx = (ny as usize) * gw + (nx as usize);
            let g_norm = (grad[nidx] / max_g).clamp(0.0, 1.0);
            let edge_cost = if grad[nidx] >= min_contrast {
                1.0 - g_norm
            } else {
                1.0
            };
            let px = win[0] as f32 + (nx as usize * step) as f32;
            let py = win[1] as f32 + (ny as usize * step) as f32;
            let perp = ((px - from_px[0]) * nx_line + (py - from_px[1]) * ny_line).abs();
            let corridor_pen = (perp / width_f).min(2.0) * 0.25;
            let next_cost = cost + base_d * (0.06 + 0.94 * edge_cost + corridor_pen);
            if next_cost < dist[nidx] {
                dist[nidx] = next_cost;
                prev[nidx] = idx;
                heap.push(DijkstraNode {
                    cost: next_cost,
                    idx: nidx,
                });
            }
        }
    }

    if prev[end_idx] == usize::MAX {
        return vec![from_px, to_px];
    }

    let mut path_rev = Vec::new();
    let mut cur = end_idx;
    while cur != usize::MAX && cur != start_idx {
        let gx = cur % gw;
        let gy = cur / gw;
        path_rev.push([
            win[0] as f32 + (gx * step) as f32 + 0.5,
            win[1] as f32 + (gy * step) as f32 + 0.5,
        ]);
        cur = prev[cur];
    }
    path_rev.push(from_px);
    path_rev.reverse();
    if let Some(last) = path_rev.last_mut() {
        *last = to_px;
    }

    simplify_polyline_rdp(&path_rev, 0.75)
}

fn simplify_polyline_rdp(pts: &[[f32; 2]], epsilon: f32) -> Vec<[f32; 2]> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let eps2 = epsilon * epsilon;
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let pa = pts[a];
        let pb = pts[b];
        let dx = pb[0] - pa[0];
        let dy = pb[1] - pa[1];
        let len2 = dx * dx + dy * dy;
        let mut max_d2 = -1.0f32;
        let mut max_i = a;
        for (i, &p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d2 = if len2 < 1e-6 {
                (p[0] - pa[0]).powi(2) + (p[1] - pa[1]).powi(2)
            } else {
                let t = (((p[0] - pa[0]) * dx + (p[1] - pa[1]) * dy) / len2).clamp(0.0, 1.0);
                let proj_x = pa[0] + t * dx;
                let proj_y = pa[1] + t * dy;
                (p[0] - proj_x).powi(2) + (p[1] - proj_y).powi(2)
            };
            if d2 > max_d2 {
                max_d2 = d2;
                max_i = i;
            }
        }
        if max_d2 > eps2 {
            keep[max_i] = true;
            stack.push((a, max_i));
            stack.push((max_i, b));
        }
    }
    pts.iter()
        .enumerate()
        .filter_map(|(i, &p)| keep[i].then_some(p))
        .collect()
}

// ─────────────────────────────── masked writes ───────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaskedWriteError {
    NotRaster,
}

/// Straight-RGBA blend of `new` over `old` with selection coverage `s` (`1..=254`),
/// premultiplied-aware. `alpha_lock` keeps `old` alpha and only lerps color.
fn blend_pixel(old: [u8; 4], new: [u8; 4], s: u8, alpha_lock: bool) -> [u8; 4] {
    if alpha_lock {
        let t = (f32::from(s) / 255.0) * (f32::from(new[3]) / 255.0);
        let mut out = old;
        for c in 0..3 {
            out[c] = (f32::from(old[c]) + (f32::from(new[c]) - f32::from(old[c])) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
        return out;
    }
    if s == 255 {
        return new;
    }
    let t = f32::from(s) / 255.0;
    let oa = f32::from(old[3]) / 255.0;
    let na = f32::from(new[3]) / 255.0;
    let ra = oa + (na - oa) * t;
    if ra <= 1e-6 {
        return [0, 0, 0, 0];
    }
    let mut out = [0u8; 4];
    for c in 0..3 {
        let po = f32::from(old[c]) * oa;
        let pn = f32::from(new[c]) * na;
        out[c] = ((po + (pn - po) * t) / ra).round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (ra * 255.0).round().clamp(0.0, 255.0) as u8;
    out
}

/// Straight-alpha source-over of `src` onto `dst`.
fn source_over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    if src[3] == 255 {
        return src;
    }
    if src[3] == 0 {
        return dst;
    }
    let sa = f32::from(src[3]) / 255.0;
    let da = f32::from(dst[3]) / 255.0;
    let ra = sa + da * (1.0 - sa);
    let mut out = [0u8; 4];
    for c in 0..3 {
        let v = (f32::from(src[c]) * sa + f32::from(dst[c]) * da * (1.0 - sa)) / ra;
        out[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (ra * 255.0).round().clamp(0.0, 255.0) as u8;
    out
}

/// Applies a per-pixel edit closure to a raster layer restricted by a [`SelectionMask`].
///
/// - Tile-level culling: only tiles overlapping `edit_rect ∩ selection.bounds_px()` (and an
///   allocated selection tile) are visited; coverage `0` never detaches a CoW tile.
/// - `s == 255` writes the closure result directly; `1..255` lerps toward it.
/// - Canvas `(cx, cy)` maps to layer-local `(cx - offset_x, cy - offset_y)`.
/// - `layer.meta.alpha_lock` keeps alpha and skips fully transparent pixels.
pub struct MaskedPixelWriter<'a> {
    layer: &'a Layer,
    selection: Option<&'a SelectionMask>,
    edit_rect: [i32; 4],
}

impl<'a> MaskedPixelWriter<'a> {
    pub fn new(
        layer: &'a Layer,
        selection: Option<&'a SelectionMask>,
        edit_rect: [i32; 4],
    ) -> Self {
        Self {
            layer,
            selection,
            edit_rect: norm_rect(edit_rect),
        }
    }

    /// Returns a sparse `TilePixelDelta` (already **not** applied) or `None` if nothing changed.
    pub fn apply(
        self,
        mut f: impl FnMut(i32, i32, [u8; 4]) -> [u8; 4],
    ) -> Result<Option<HistoryOp>, MaskedWriteError> {
        let LayerContent::Raster(surf) = &self.layer.content else {
            return Err(MaskedWriteError::NotRaster);
        };
        let mut region = self.edit_rect;
        if let Some(sel) = self.selection {
            let Some(b) = sel.bounds_px else {
                return Ok(None);
            };
            let Some(r) = rect_isect(region, b) else {
                return Ok(None);
            };
            region = r;
        }
        if region[0] >= region[2] || region[1] >= region[3] {
            return Ok(None);
        }
        let (ox, oy) = (self.layer.meta.offset_x, self.layer.meta.offset_y);
        let local = shift_rect(region, -ox, -oy);
        let alpha_lock = self.layer.meta.alpha_lock;
        let mut reader = self.selection.map(SelectionReader::new);
        let mut deltas: Vec<(TileCoord, Option<TileEntry>, Option<TileEntry>)> = Vec::new();

        for coord in tiles_in_rect(local) {
            let tr = tile_rect(coord);
            let Some(sub) = rect_isect(tr, local) else {
                continue;
            };
            if let Some(sel) = self.selection
                && !sel.may_overlap(shift_rect(sub, ox, oy))
            {
                continue;
            }
            let old_entry = surf.get_tile(coord);
            let mut new_buf: Option<Vec<u8>> = None;
            for ly in sub[1]..sub[3] {
                let row = ((ly - tr[1]) as usize) * TSU;
                for lx in sub[0]..sub[2] {
                    let (cx, cy) = (lx + ox, ly + oy);
                    let s = match reader.as_mut() {
                        Some(r) => r.get(cx, cy),
                        None => 255,
                    };
                    if s == 0 {
                        continue;
                    }
                    let off = (row + (lx - tr[0]) as usize) * 4;
                    let old = match (&new_buf, old_entry) {
                        (Some(b), _) => [b[off], b[off + 1], b[off + 2], b[off + 3]],
                        (None, Some(e)) => [
                            e.data[off],
                            e.data[off + 1],
                            e.data[off + 2],
                            e.data[off + 3],
                        ],
                        (None, None) => [0, 0, 0, 0],
                    };
                    if alpha_lock && old[3] == 0 {
                        continue;
                    }
                    let desired = f(cx, cy, old);
                    let mut mixed = blend_pixel(old, desired, s, alpha_lock);
                    if alpha_lock {
                        mixed[3] = old[3];
                    }
                    if mixed == old {
                        continue;
                    }
                    let buf = new_buf.get_or_insert_with(|| match old_entry {
                        Some(e) => (*e.data).clone(),
                        None => vec![0u8; CPU_TILE_RGBA_BYTES],
                    });
                    buf[off..off + 4].copy_from_slice(&mixed);
                }
            }
            if let Some(buf) = new_buf {
                let after = if buf.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                    None
                } else {
                    Some(TileEntry::from_bytes(buf, next_write_rev()))
                };
                deltas.push((coord, old_entry.cloned(), after));
            }
        }
        if deltas.is_empty() {
            return Ok(None);
        }
        deltas.sort_by_key(|(c, _, _)| (c.ty, c.tx));
        Ok(Some(HistoryOp::TilePixelDelta {
            layer_id: self.layer.meta.id,
            tiles: deltas,
        }))
    }
}

/// Convenience wrapper over [`MaskedPixelWriter`].
pub fn apply_masked_write(
    layer: &Layer,
    selection: Option<&SelectionMask>,
    edit_rect: [i32; 4],
    f: impl FnMut(i32, i32, [u8; 4]) -> [u8; 4],
) -> Result<Option<HistoryOp>, MaskedWriteError> {
    MaskedPixelWriter::new(layer, selection, edit_rect).apply(f)
}

/// Multiplies the alpha channel of `rgba` (`region` canvas rect, row-major) by selection coverage.
pub fn apply_selection_alpha(sel: &SelectionMask, region: [i32; 4], rgba: &mut [u8]) {
    let w = (region[2] - region[0]) as usize;
    let mut rd = SelectionReader::new(sel);
    for y in region[1]..region[3] {
        for x in region[0]..region[2] {
            let s = u32::from(rd.get(x, y));
            let off = (((y - region[1]) as usize) * w + (x - region[0]) as usize) * 4 + 3;
            rgba[off] = ((u32::from(rgba[off]) * s + 127) / 255) as u8;
        }
    }
}

/// Sparse extraction of the selected part of a raster layer into a new surface whose local origin
/// is `region[0..2]` (so the new layer sits at `offset = region[0..2]`).
fn extract_selected_surface(layer: &Layer, sel: &SelectionMask, region: [i32; 4]) -> TiledSurface {
    let Some(src) = layer.raster_surface() else {
        return TiledSurface::new();
    };
    let (ox, oy) = (layer.meta.offset_x, layer.meta.offset_y);
    let (w, h) = (region[2] - region[0], region[3] - region[1]);
    let layer_canvas = layer.canvas_bounds_px();
    let mut rd = SelectionReader::new(sel);
    let mut bufs = Vec::new();
    for coord in tiles_in_rect([0, 0, w, h]) {
        let Some(sub) = rect_isect(tile_rect(coord), [0, 0, w, h]) else {
            continue;
        };
        let canvas_sub = shift_rect(sub, region[0], region[1]);
        if layer_canvas.is_none_or(|lb| rect_isect(lb, canvas_sub).is_none())
            || !sel.may_overlap(canvas_sub)
        {
            continue;
        }
        let tr = tile_rect(coord);
        let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
        let mut any = false;
        for y in sub[1]..sub[3] {
            for x in sub[0]..sub[2] {
                let (cx, cy) = (x + region[0], y + region[1]);
                let s = rd.get(cx, cy);
                if s == 0 {
                    continue;
                }
                let mut px =
                    src.get_pixel(i64::from(cx) - i64::from(ox), i64::from(cy) - i64::from(oy));
                if px[3] == 0 {
                    continue;
                }
                if s != 255 {
                    px[3] = ((u32::from(px[3]) * u32::from(s) + 127) / 255) as u8;
                }
                let off = (((y - tr[1]) as usize) * TSU + (x - tr[0]) as usize) * 4;
                buf[off..off + 4].copy_from_slice(&px);
                any = true;
            }
        }
        if any {
            bufs.push((coord, buf));
        }
    }
    TiledSurface::from_tile_buffers(bufs)
}

/// A named selection channel saved on an [`EditorDocument`] (CoW tile-shared; 0 bytes copied on save).
#[derive(Debug, Clone)]
pub struct SavedSelection {
    pub id: u64,
    pub name: String,
    pub mask: SelectionMask,
}

/// Persistent CoW floating session for Move Tool pixel moves (`MoveSelectedPixels`).
/// Stays alive across multiple drags and arrow-key nudges on the same layer until the user
/// deselects, changes selection/layer, undoes, or performs another edit — matching Photoshop:
/// - Intermediate drop positions never carve holes into the underlying background.
/// - Moving partially or fully past the canvas edge and back never crops the floating pixels
///   or selection mask.
#[derive(Debug, Clone)]
pub struct FloatingMoveSession {
    pub gesture_id: Option<String>,
    pub layer_id: LayerId,
    pub base_surface: TiledSurface,
    pub base_selection: SelectionMask,
    pub floating_surface: TiledSurface,
    pub base_region: [i32; 4],
    pub cleared_surface: TiledSurface,
    pub gesture_start_surface: TiledSurface,
    pub gesture_start_selection: Option<SelectionMask>,
    pub total_dx: i32,
    pub total_dy: i32,
}

/// Composites `floating` (whose local `(0, 0)` corresponds to `dst_rect[0..2]` in canvas coords)
/// over a CoW clone of `base` (whose layer offset is `layer_offset`).
fn composite_floating_over(
    base: &TiledSurface,
    layer_offset: [i32; 2],
    floating: &TiledSurface,
    dst_rect: [i32; 4],
) -> TiledSurface {
    let mut out = base.clone();
    let float_w = dst_rect[2] - dst_rect[0];
    let float_h = dst_rect[3] - dst_rect[1];
    if floating.is_empty() || float_w <= 0 || float_h <= 0 {
        return out;
    }
    let local_x0 = dst_rect[0].saturating_sub(layer_offset[0]);
    let local_y0 = dst_rect[1].saturating_sub(layer_offset[1]);
    let local_rect = [
        local_x0,
        local_y0,
        local_x0.saturating_add(float_w),
        local_y0.saturating_add(float_h),
    ];
    for coord in tiles_in_rect(local_rect) {
        let tr = tile_rect(coord);
        let Some(sub) = rect_isect(tr, local_rect) else {
            continue;
        };
        let old_entry = out.get_tile(coord);
        let mut new_buf: Option<Vec<u8>> = None;
        for ly in sub[1]..sub[3] {
            let fy = i64::from(ly) - i64::from(local_y0);
            let row = ((ly - tr[1]) as usize) * TSU;
            for lx in sub[0]..sub[2] {
                let fx = i64::from(lx) - i64::from(local_x0);
                let src = floating.get_pixel(fx, fy);
                if src[3] == 0 {
                    continue;
                }
                let off = (row + (lx - tr[0]) as usize) * 4;
                let dst = match (&new_buf, old_entry) {
                    (Some(b), _) => [b[off], b[off + 1], b[off + 2], b[off + 3]],
                    (None, Some(e)) => [
                        e.data[off],
                        e.data[off + 1],
                        e.data[off + 2],
                        e.data[off + 3],
                    ],
                    (None, None) => [0, 0, 0, 0],
                };
                let mixed = source_over(dst, src);
                if mixed == dst {
                    continue;
                }
                let buf = new_buf.get_or_insert_with(|| match old_entry {
                    Some(e) => (*e.data).clone(),
                    None => vec![0u8; CPU_TILE_RGBA_BYTES],
                });
                buf[off..off + 4].copy_from_slice(&mixed);
            }
        }
        if let Some(buf) = new_buf {
            let entry = if buf.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                None
            } else {
                Some(TileEntry::from_bytes(buf, next_write_rev()))
            };
            out.set_tile(coord, entry);
        }
    }
    out
}

/// Builds a sparse `TilePixelDelta` representing every tile that differs between `before` and `after`.
fn diff_surfaces_to_delta(
    layer_id: LayerId,
    before: &TiledSurface,
    after: &TiledSurface,
) -> Option<HistoryOp> {
    let mut coords: HashSet<TileCoord> = HashSet::new();
    coords.extend(before.tiles().keys().copied());
    coords.extend(after.tiles().keys().copied());
    let mut tiles: Vec<(TileCoord, Option<TileEntry>, Option<TileEntry>)> = Vec::new();
    for coord in coords {
        let a = before.get_tile(coord);
        let b = after.get_tile(coord);
        let same = match (a, b) {
            (None, None) => true,
            (Some(ea), Some(eb)) => ea.ptr_id() == eb.ptr_id(),
            _ => false,
        };
        if !same {
            tiles.push((coord, a.cloned(), b.cloned()));
        }
    }
    if tiles.is_empty() {
        return None;
    }
    tiles.sort_by_key(|(c, _, _)| (c.ty, c.tx));
    Some(HistoryOp::TilePixelDelta { layer_id, tiles })
}

// ─────────────────────────────── document integration ───────────────────────────────

/// Interior-mutable contour cache keyed by `selection_revision` (shared-read friendly).
#[derive(Debug, Default)]
pub struct ContourCache(Mutex<Option<(u64, Arc<ContourSegments>)>>);

impl Clone for ContourCache {
    fn clone(&self) -> Self {
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self(Mutex::new(g.clone()))
    }
}

impl EditorDocument {
    pub fn selection(&self) -> Option<&SelectionMask> {
        self.selection.as_ref()
    }

    pub fn selection_bounds(&self) -> Option<[i32; 4]> {
        self.selection.as_ref().and_then(SelectionMask::bounds_px)
    }

    pub fn can_reselect(&self) -> bool {
        self.selection.is_none() && self.last_selection.is_some()
    }

    pub fn selection_summary(&self) -> Option<SelectionSummary> {
        let sel = self.selection.as_ref()?;
        Some(SelectionSummary {
            bounds_px: sel.bounds_px()?,
            revision: self.selection_revision,
            is_rect: sel.is_rect(),
        })
    }

    /// Cached marching-ants contours (canvas pixel coordinates), recomputed only when
    /// `selection_revision` changes. Empty when there is no selection.
    pub fn selection_contours(&self) -> Arc<ContourSegments> {
        let Some(sel) = self.selection.as_ref() else {
            return Arc::new(Vec::new());
        };
        let mut g = self
            .contour_cache
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((rev, arc)) = g.as_ref()
            && *rev == self.selection_revision
        {
            return Arc::clone(arc);
        }
        let arc = Arc::new(sel.extract_selection_contours(self.canvas_width, self.canvas_height));
        *g = Some((self.selection_revision, Arc::clone(&arc)));
        arc
    }

    /// Installs `sel` as the live selection (bumps `selection_revision`, no history).
    pub(crate) fn install_selection(&mut self, mut sel: Option<SelectionMask>) {
        self.selection_revision += 1;
        if let Some(s) = sel.as_mut() {
            s.revision = self.selection_revision;
        }
        self.selection = sel;
    }

    /// Commits a selection change as one Undo step (`HistoryOp::SetSelection`).
    pub fn commit_selection(&mut self, new: Option<SelectionMask>, label: impl Into<String>) {
        if self.selection.is_none() && new.is_none() {
            return;
        }
        let op = HistoryOp::SetSelection {
            old: self.selection.clone(),
            new,
        };
        self.apply_history_op(&op, true);
        self.push_history(HistoryRecord::new(label, op, None));
    }

    fn active_layer_index(&self) -> Result<usize, (&'static str, String)> {
        let id = self
            .active_layer_id
            .ok_or(("no_active_layer", "no active layer selected".to_owned()))?;
        self.layers
            .iter()
            .position(|l| l.meta.id == id)
            .ok_or(("layer_not_found", "active layer not found".to_owned()))
    }

    fn writable_active_layer_index(&self) -> Result<usize, (&'static str, String)> {
        let idx = self.active_layer_index()?;
        let l = &self.layers[idx];
        if l.meta.locked {
            return Err(("layer_locked", format!("layer '{}' is locked", l.meta.name)));
        }
        if !l.meta.visible {
            return Err((
                "layer_hidden",
                format!("layer '{}' is hidden; show it to edit pixels", l.meta.name),
            ));
        }
        if l.raster_surface().is_none() {
            return Err((
                "unsupported_layer_kind",
                format!("layer '{}' is not a raster layer", l.meta.name),
            ));
        }
        Ok(idx)
    }

    fn require_selection(&self) -> Result<&SelectionMask, (&'static str, String)> {
        self.selection
            .as_ref()
            .ok_or(("no_selection", "there is no active selection".to_owned()))
    }

    fn paint_selection(
        &mut self,
        label: String,
        f: impl FnMut(i32, i32, [u8; 4]) -> [u8; 4],
    ) -> CmdResult {
        let idx = self.writable_active_layer_index()?;
        let canvas = canvas_rect(self.canvas_width, self.canvas_height);
        let op = MaskedPixelWriter::new(&self.layers[idx], self.selection.as_ref(), canvas)
            .apply(f)
            .map_err(|_| ("unsupported_layer_kind", "not a raster layer".to_owned()))?;
        if let Some(op) = op {
            self.apply_history_op(&op, true);
            self.push_history(HistoryRecord::new(label, op, None));
        }
        Ok(())
    }

    fn layer_via(&mut self, new_id: LayerId, cut: bool) -> CmdResult {
        let idx = if cut {
            self.writable_active_layer_index()?
        } else {
            let i = self.active_layer_index()?;
            if self.layers[i].raster_surface().is_none() {
                return Err((
                    "unsupported_layer_kind",
                    "active layer is not a raster layer".to_owned(),
                ));
            }
            i
        };
        let prev_active = self.active_layer_id;
        let prev_selected = self.selected_layer_ids.clone();
        let Some(sel) = self.selection.as_ref() else {
            if cut {
                return Err(("no_selection", "there is no active selection".to_owned()));
            }
            let mut cloned = self.layers[idx].clone();
            cloned.meta.id = new_id;
            cloned.meta.name = format!("{} copy", cloned.meta.name);
            let op = HistoryOp::AddLayer {
                index: idx + 1,
                layer: cloned,
                prev_active,
                prev_selected,
            };
            self.apply_history_op(&op, true);
            self.push_history(HistoryRecord::new("Layer via Copy", op, None));
            return Ok(());
        };
        let region = sel
            .bounds_px()
            .and_then(|b| rect_isect(b, canvas_rect(self.canvas_width, self.canvas_height)))
            .ok_or(("no_selection", "selection is empty".to_owned()))?;
        let surface = extract_selected_surface(&self.layers[idx], sel, region);
        if surface.is_empty() {
            return Err((
                "nothing_to_copy",
                "selection contains no pixels on the active layer".to_owned(),
            ));
        }
        let src_name = self.layers[idx].meta.name.clone();
        let mut new_layer = Layer::new_raster_with_surface(
            new_id,
            format!("{src_name} {}", if cut { "cut" } else { "copy" }),
            surface,
        );
        new_layer.meta.offset_x = region[0];
        new_layer.meta.offset_y = region[1];
        let add = HistoryOp::AddLayer {
            index: idx + 1,
            layer: new_layer,
            prev_active,
            prev_selected,
        };
        let (op, label) = if cut {
            let clear = MaskedPixelWriter::new(&self.layers[idx], Some(sel), region)
                .apply(|_, _, p| [p[0], p[1], p[2], 0])
                .map_err(|_| ("unsupported_layer_kind", "not a raster layer".to_owned()))?;
            match clear {
                Some(clear) => (HistoryOp::Batch(vec![clear, add]), "Layer via Cut"),
                None => (add, "Layer via Cut"),
            }
        } else {
            (add, "Layer via Copy")
        };
        self.apply_history_op(&op, true);
        self.push_history(HistoryRecord::new(label, op, None));
        Ok(())
    }

    fn move_selected_pixels(&mut self, dx: i32, dy: i32, gesture_id: Option<&str>) -> CmdResult {
        let idx = self.writable_active_layer_index()?;
        let layer_id = self.layers[idx].meta.id;
        let (w, h) = (self.canvas_width, self.canvas_height);
        let continuing_session = self
            .floating_move
            .as_ref()
            .is_some_and(|s| s.layer_id == layer_id);

        if dx == 0 && dy == 0 {
            if !continuing_session {
                self.require_selection()?;
            }
            return Ok(());
        }

        if !continuing_session {
            self.floating_move = None;
            let sel = self.require_selection()?.clone();
            let canvas = canvas_rect(w, h);
            let region = sel
                .bounds_px()
                .and_then(|b| rect_isect(b, canvas))
                .ok_or(("no_selection", "selection is empty".to_owned()))?;
            let base_surface = self.layers[idx]
                .raster_surface()
                .cloned()
                .ok_or(("unsupported_layer_kind", "not a raster layer".to_owned()))?;
            let floating_surface = extract_selected_surface(&self.layers[idx], &sel, region);
            let mut cleared_surface = base_surface.clone();
            if !floating_surface.is_empty()
                && let Some(HistoryOp::TilePixelDelta { tiles, .. }) =
                    MaskedPixelWriter::new(&self.layers[idx], Some(&sel), region)
                        .apply(|_, _, p| [p[0], p[1], p[2], 0])
                        .map_err(|_| ("unsupported_layer_kind", "not a raster layer".to_owned()))?
            {
                for (coord, _, after) in tiles {
                    cleared_surface.set_tile(coord, after);
                }
            }
            self.floating_move = Some(FloatingMoveSession {
                gesture_id: gesture_id.map(str::to_owned),
                layer_id,
                gesture_start_surface: base_surface.clone(),
                gesture_start_selection: Some(sel.clone()),
                base_surface,
                base_selection: sel,
                floating_surface,
                base_region: region,
                cleared_surface,
                total_dx: 0,
                total_dy: 0,
            });
        } else {
            let same_gesture = gesture_id.is_some()
                && self
                    .floating_move
                    .as_ref()
                    .and_then(|s| s.gesture_id.as_deref())
                    == gesture_id;
            if !same_gesture {
                let current_surface = self.layers[idx]
                    .raster_surface()
                    .cloned()
                    .ok_or(("unsupported_layer_kind", "not a raster layer".to_owned()))?;
                let current_sel = self.selection.clone();
                if let Some(session) = self.floating_move.as_mut() {
                    session.gesture_id = gesture_id.map(str::to_owned);
                    session.gesture_start_surface = current_surface;
                    session.gesture_start_selection = current_sel;
                }
            }
        }

        let (ox, oy) = (
            self.layers[idx].meta.offset_x,
            self.layers[idx].meta.offset_y,
        );
        let session = self.floating_move.as_mut().expect("session initialized");
        let new_dx = session.total_dx.saturating_add(dx);
        let new_dy = session.total_dy.saturating_add(dy);
        let float_w = session.base_region[2] - session.base_region[0];
        let float_h = session.base_region[3] - session.base_region[1];
        let dst_x = session.base_region[0].saturating_add(new_dx);
        let dst_y = session.base_region[1].saturating_add(new_dy);

        let new_surface = if session.floating_surface.is_empty() {
            session.base_surface.clone()
        } else {
            composite_floating_over(
                &session.cleared_surface,
                [ox, oy],
                &session.floating_surface,
                [
                    dst_x,
                    dst_y,
                    dst_x.saturating_add(float_w),
                    dst_y.saturating_add(float_h),
                ],
            )
        };
        let delta_op =
            diff_surfaces_to_delta(layer_id, &session.gesture_start_surface, &new_surface);
        let new_sel = session.base_selection.offset(new_dx, new_dy, w, h);
        let sel_op = HistoryOp::SetSelection {
            old: session.gesture_start_selection.clone(),
            new: new_sel.clone(),
        };
        session.total_dx = new_dx;
        session.total_dy = new_dy;

        // Apply new surface and selection directly to the live document.
        let prev_bounds = self.layers[idx].canvas_bounds_px();
        if let Some(surf) = self.layers[idx].raster_surface_mut() {
            *surf = new_surface;
        }
        if delta_op.is_some() {
            self.layers[idx].thumb_revision += 1;
            self.invalidate_layer_region(idx, prev_bounds);
            self.doc_revision += 1;
        }
        self.install_selection(new_sel);

        let full_op = match delta_op {
            Some(d) => HistoryOp::Batch(vec![d, sel_op]),
            None => sel_op,
        };
        let gkey = gesture_id.map(str::to_owned);
        self.push_history_keeping_floating(HistoryRecord::new(
            "Move Selection Pixels",
            full_op,
            gkey,
        ));
        Ok(())
    }

    /// Crops the document canvas to `rect` (`[x0, y0, x1_excl, y1_excl]` in canvas pixels),
    /// clamping to `[0..canvas_width, 0..canvas_height]` and pushing an atomic
    /// `HistoryOp::CropDocument` that shifts all layers, masks, and guides and clears any
    /// active selection (preserving it for Undo).
    pub fn crop_to_rect(&mut self, rect: [i32; 4]) -> CmdResult {
        self.crop_to_rect_labeled(rect, "Crop Canvas")
    }

    fn crop_to_rect_labeled(&mut self, rect: [i32; 4], label_prefix: &str) -> CmdResult {
        if rect[0] >= rect[2] || rect[1] >= rect[3] {
            return Err((
                "invalid_crop_rect",
                format!(
                    "crop rectangle [{}, {}, {}, {}] must have x0 < x1 and y0 < y1",
                    rect[0], rect[1], rect[2], rect[3]
                ),
            ));
        }
        let canvas = canvas_rect(self.canvas_width, self.canvas_height);
        let b = rect_isect(rect, canvas).ok_or_else(|| {
            (
                "invalid_crop_rect",
                format!(
                    "crop rectangle [{}, {}, {}, {}] is empty after clamping to canvas {}×{}",
                    rect[0], rect[1], rect[2], rect[3], self.canvas_width, self.canvas_height
                ),
            )
        })?;
        let (nw, nh) = ((b[2] - b[0]) as u32, (b[3] - b[1]) as u32);
        let (shift_x, shift_y) = (-b[0], -b[1]);
        if nw == self.canvas_width
            && nh == self.canvas_height
            && shift_x == 0
            && shift_y == 0
            && self.selection.is_none()
        {
            return Ok(());
        }
        self.floating_move = None;
        let new_guides = self
            .guides
            .iter()
            .map(|g| {
                let mut g = g.clone();
                g.position_px -= match g.orientation {
                    editor_protocol::GuideOrientation::Vertical => b[0] as f32,
                    editor_protocol::GuideOrientation::Horizontal => b[1] as f32,
                };
                g
            })
            .collect();
        let op = HistoryOp::CropDocument {
            old_width: self.canvas_width,
            old_height: self.canvas_height,
            new_width: nw,
            new_height: nh,
            shift_x,
            shift_y,
            old_guides: self.guides.clone(),
            new_guides,
            old_selection: self.selection.clone(),
        };
        self.apply_history_op(&op, true);
        self.push_history(HistoryRecord::new(
            format!("{label_prefix} {nw}×{nh}"),
            op,
            None,
        ));
        Ok(())
    }

    fn crop_to_selection(&mut self) -> CmdResult {
        let canvas = canvas_rect(self.canvas_width, self.canvas_height);
        let b = self
            .require_selection()?
            .bounds_px()
            .and_then(|b| rect_isect(b, canvas))
            .ok_or(("no_selection", "selection is empty".to_owned()))?;
        if b == canvas {
            return Ok(());
        }
        self.crop_to_rect_labeled(b, "Crop to Selection")
    }

    /// Executes one selection / masked-edit command on this document.
    pub fn apply_selection_command(
        &mut self,
        cmd: &EditorCommand,
        new_layer_id: LayerId,
    ) -> CmdResult {
        let (w, h) = (self.canvas_width, self.canvas_height);
        match cmd {
            EditorCommand::SelectAll => {
                let sel = SelectionMask::select_all(w, h);
                self.commit_selection(sel, "Select All");
            }
            EditorCommand::Deselect => self.commit_selection(None, "Deselect"),
            EditorCommand::Reselect => {
                let Some(last) = self.last_selection.clone() else {
                    return Err(("nothing_to_reselect", "no previous selection".to_owned()));
                };
                self.commit_selection(Some(last), "Reselect");
            }
            EditorCommand::InvertSelection => {
                let inv = self.require_selection()?.inverted(w, h);
                self.commit_selection(inv, "Inverse Selection");
            }
            EditorCommand::SelectRect {
                rect,
                mode,
                feather_px,
            } => {
                let shape = SelectionMask::from_rect(*rect, w, h, feather_px.clamp(0.0, 1000.0));
                self.apply_shape(shape, *mode, "Rectangular Marquee");
            }
            EditorCommand::SelectEllipse {
                rect,
                mode,
                feather_px,
                anti_alias,
            } => {
                let shape = SelectionMask::from_ellipse(
                    *rect,
                    w,
                    h,
                    feather_px.clamp(0.0, 1000.0),
                    *anti_alias,
                );
                self.apply_shape(shape, *mode, "Elliptical Marquee");
            }
            EditorCommand::SelectPolygon {
                points,
                mode,
                feather_px,
                anti_alias,
            } => {
                let shape = SelectionMask::from_polygon(
                    points,
                    w,
                    h,
                    feather_px.clamp(0.0, 1000.0),
                    *anti_alias,
                );
                self.apply_shape(shape, *mode, "Lasso Selection");
            }
            EditorCommand::SelectMagicWand {
                seed_px,
                tolerance,
                contiguous,
                sample_all_layers,
                anti_alias,
                mode,
                feather_px,
            } => {
                let shape = select_magic_wand_mask(
                    self,
                    *seed_px,
                    *tolerance,
                    *contiguous,
                    *sample_all_layers,
                    *anti_alias,
                    feather_px.clamp(0.0, 1000.0),
                )?;
                self.apply_shape(shape, *mode, "Magic Wand");
            }
            EditorCommand::ExpandSelection { radius_px } => {
                let sel = self.require_selection()?;
                if *radius_px == 0 {
                    return Ok(());
                }
                let r = (*radius_px).min(256);
                let expanded = sel.expand(r, w, h);
                self.commit_selection(expanded, format!("Expand Selection {r} px"));
            }
            EditorCommand::ContractSelection { radius_px } => {
                let sel = self.require_selection()?;
                if *radius_px == 0 {
                    return Ok(());
                }
                let r = (*radius_px).min(256);
                let contracted = sel.contract(r, w, h);
                self.commit_selection(contracted, format!("Contract Selection {r} px"));
            }
            EditorCommand::OffsetSelection { dx, dy } => {
                let sel = self.require_selection()?;
                if *dx == 0 && *dy == 0 {
                    return Ok(());
                }
                let moved = sel.offset(*dx, *dy, w, h);
                self.commit_selection(moved, "Move Selection");
            }
            EditorCommand::MoveSelectedPixels { dx, dy, gesture_id } => {
                self.move_selected_pixels(*dx, *dy, gesture_id.as_deref())?;
            }
            EditorCommand::LoadSelectionFromLayer { layer_id, mode } => {
                let layer = self
                    .layers
                    .iter()
                    .find(|l| l.meta.id == *layer_id)
                    .ok_or(("layer_not_found", "layer not found".to_owned()))?;
                if layer.raster_surface().is_none() {
                    return Err(("unsupported_layer_kind", "not a raster layer".to_owned()));
                }
                let Some(shape) = SelectionMask::from_layer_alpha(layer, w, h) else {
                    return Err((
                        "selection_empty",
                        format!(
                            "layer '{}' has no pixels inside the canvas",
                            layer.meta.name
                        ),
                    ));
                };
                self.apply_shape(Some(shape), *mode, "Load Selection");
            }
            EditorCommand::LoadSelectionFromMask { layer_id, mode } => {
                let layer = self
                    .layers
                    .iter()
                    .find(|l| l.meta.id == *layer_id)
                    .ok_or(("layer_not_found", "layer not found".to_owned()))?;
                let Some(mask) = layer.mask.as_ref() else {
                    return Err((
                        "no_layer_mask",
                        format!("layer '{}' has no mask", layer.meta.name),
                    ));
                };
                let Some(shape) = SelectionMask::from_layer_mask(
                    mask,
                    layer.meta.mask_offset_x,
                    layer.meta.mask_offset_y,
                    w,
                    h,
                ) else {
                    return Err((
                        "selection_empty",
                        format!(
                            "mask on layer '{}' has no revealed pixels inside the canvas",
                            layer.meta.name
                        ),
                    ));
                };
                self.apply_shape(Some(shape), *mode, "Load Selection from Mask");
            }
            EditorCommand::SaveSelection {
                name,
                overwrite_id,
                mode,
            } => {
                let active = self.require_selection()?.clone();
                if let Some(target_id) = overwrite_id {
                    let Some(slot) = self
                        .saved_selections
                        .iter_mut()
                        .find(|s| s.id == *target_id)
                    else {
                        return Err((
                            "saved_selection_not_found",
                            format!("saved selection {target_id} not found"),
                        ));
                    };
                    let combined = SelectionMask::combine(Some(&slot.mask), active, *mode, w, h)
                        .ok_or_else(|| {
                            (
                                "selection_empty",
                                "resulting saved selection would be empty".to_owned(),
                            )
                        })?;
                    slot.mask = combined;
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        slot.name = trimmed.to_owned();
                    }
                } else {
                    let id = self.next_saved_selection_id;
                    self.next_saved_selection_id = self.next_saved_selection_id.saturating_add(1);
                    let trimmed = name.trim();
                    let final_name = if trimmed.is_empty() {
                        format!("Selection {id}")
                    } else {
                        trimmed.to_owned()
                    };
                    self.saved_selections.push(SavedSelection {
                        id,
                        name: final_name,
                        mask: active,
                    });
                }
                self.doc_revision += 1;
            }
            EditorCommand::LoadSavedSelection { id, mode, invert } => {
                let Some(saved) = self.saved_selections.iter().find(|s| s.id == *id).cloned()
                else {
                    return Err((
                        "saved_selection_not_found",
                        format!("saved selection {id} not found"),
                    ));
                };
                let shape = if *invert {
                    saved.mask.inverted(w, h)
                } else {
                    Some(saved.mask)
                };
                self.apply_shape(shape, *mode, &format!("Load Selection '{}'", saved.name));
            }
            EditorCommand::DeleteSavedSelection { id } => {
                let before = self.saved_selections.len();
                self.saved_selections.retain(|s| s.id != *id);
                if self.saved_selections.len() == before {
                    return Err((
                        "saved_selection_not_found",
                        format!("saved selection {id} not found"),
                    ));
                }
                self.doc_revision += 1;
            }
            EditorCommand::FeatherSelection { radius_px } => {
                let sel = self.require_selection()?;
                if *radius_px <= 0.0 {
                    return Ok(());
                }
                let r = radius_px.clamp(0.0, 1000.0);
                let feathered = sel.feathered(r, w, h);
                self.commit_selection(feathered, format!("Feather Selection {r:.1} px"));
            }
            EditorCommand::ClearSelectionPixels => {
                if self.active_edit_target == LayerEditTarget::Mask {
                    let idx = self.active_layer_index()?;
                    if !self.layers[idx].meta.locked
                        && let Some(old_mask) = self.layers[idx].mask.clone()
                    {
                        let sel = self.require_selection()?.clone();
                        let (mox, moy) = (
                            self.layers[idx].meta.mask_offset_x,
                            self.layers[idx].meta.mask_offset_y,
                        );
                        let (new_mask, changed) =
                            paint_value_into_mask(&old_mask, mox, moy, w, h, Some(&sel), 0);
                        if changed {
                            let layer_id = self.layers[idx].meta.id;
                            let enabled = self.layers[idx].meta.mask_enabled;
                            let op = HistoryOp::SetLayerMask {
                                layer_id,
                                old_mask: Some(old_mask),
                                new_mask: Some(new_mask),
                                old_enabled: enabled,
                                new_enabled: enabled,
                            };
                            self.apply_history_op(&op, true);
                            self.push_history(HistoryRecord::new("Clear Mask Selection", op, None));
                        }
                        return Ok(());
                    }
                }
                let idx = self.writable_active_layer_index()?;
                if self.layers[idx].meta.alpha_lock {
                    return Err((
                        "layer_alpha_locked",
                        format!(
                            "layer '{}' has locked transparency; cannot clear pixels",
                            self.layers[idx].meta.name
                        ),
                    ));
                }
                self.paint_selection("Clear Selection".to_owned(), |_, _, p| {
                    [p[0], p[1], p[2], 0]
                })?;
            }
            EditorCommand::FillSelection { rgba } => {
                let c = *rgba;
                if self.active_edit_target == LayerEditTarget::Mask {
                    let idx = self.active_layer_index()?;
                    if !self.layers[idx].meta.locked
                        && let Some(old_mask) = self.layers[idx].mask.clone()
                    {
                        let val = ((0.299 * f32::from(c[0])
                            + 0.587 * f32::from(c[1])
                            + 0.114 * f32::from(c[2]))
                        .round()
                        .clamp(0.0, 255.0)) as u8;
                        let (mox, moy) = (
                            self.layers[idx].meta.mask_offset_x,
                            self.layers[idx].meta.mask_offset_y,
                        );
                        let (new_mask, changed) = paint_value_into_mask(
                            &old_mask,
                            mox,
                            moy,
                            w,
                            h,
                            self.selection.as_ref(),
                            val,
                        );
                        if changed {
                            let layer_id = self.layers[idx].meta.id;
                            let enabled = self.layers[idx].meta.mask_enabled;
                            let op = HistoryOp::SetLayerMask {
                                layer_id,
                                old_mask: Some(old_mask),
                                new_mask: Some(new_mask),
                                old_enabled: enabled,
                                new_enabled: enabled,
                            };
                            self.apply_history_op(&op, true);
                            self.push_history(HistoryRecord::new(
                                format!("Fill Mask ({val})"),
                                op,
                                None,
                            ));
                        }
                        return Ok(());
                    }
                }
                self.paint_selection(
                    format!("Fill #{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
                    move |_, _, old| source_over(old, c),
                )?;
            }
            EditorCommand::StrokeSelection {
                rgba,
                width_px,
                position,
            } => {
                let c = *rgba;
                let sel = self.require_selection()?.clone();
                let width = width_px.round().clamp(1.0, 200.0) as u32;
                let (outer_opt, inner_opt) = match position {
                    editor_protocol::SelectionStrokePosition::Inside => {
                        (Some(sel.clone()), sel.contract(width, w, h))
                    }
                    editor_protocol::SelectionStrokePosition::Outside => {
                        (sel.expand(width, w, h), Some(sel))
                    }
                    editor_protocol::SelectionStrokePosition::Center => {
                        let out_r = width.div_ceil(2);
                        let in_r = width / 2;
                        let outer = if out_r > 0 {
                            sel.expand(out_r, w, h)
                        } else {
                            Some(sel.clone())
                        };
                        let inner = if in_r > 0 {
                            sel.contract(in_r, w, h)
                        } else {
                            Some(sel)
                        };
                        (outer, inner)
                    }
                };
                let Some(outer) = outer_opt else {
                    return Ok(());
                };
                let Some([bx0, by0, bx1, by1]) = outer.bounds_px() else {
                    return Ok(());
                };
                let mut ring = TiledMask::hide_all();
                for py in by0..by1 {
                    for px in bx0..bx1 {
                        let oa = outer.alpha_at(px, py);
                        if oa == 0 {
                            continue;
                        }
                        let ia = inner_opt.as_ref().map_or(0, |m| m.alpha_at(px, py));
                        let ra = oa.saturating_sub(ia);
                        if ra > 0 {
                            ring.set_alpha(i64::from(px), i64::from(py), ra);
                        }
                    }
                }
                let Some(ring_mask) = SelectionMask::from_tiled_mask(ring, w, h) else {
                    return Ok(());
                };
                if self.active_edit_target == LayerEditTarget::Mask {
                    let idx = self.active_layer_index()?;
                    if !self.layers[idx].meta.locked
                        && let Some(old_mask) = self.layers[idx].mask.clone()
                    {
                        let val = ((0.299 * f32::from(c[0])
                            + 0.587 * f32::from(c[1])
                            + 0.114 * f32::from(c[2]))
                        .round()
                        .clamp(0.0, 255.0)) as u8;
                        let (mox, moy) = (
                            self.layers[idx].meta.mask_offset_x,
                            self.layers[idx].meta.mask_offset_y,
                        );
                        let (new_mask, changed) =
                            paint_value_into_mask(&old_mask, mox, moy, w, h, Some(&ring_mask), val);
                        if changed {
                            let layer_id = self.layers[idx].meta.id;
                            let enabled = self.layers[idx].meta.mask_enabled;
                            let op = HistoryOp::SetLayerMask {
                                layer_id,
                                old_mask: Some(old_mask),
                                new_mask: Some(new_mask),
                                old_enabled: enabled,
                                new_enabled: enabled,
                            };
                            self.apply_history_op(&op, true);
                            self.push_history(HistoryRecord::new(
                                format!("Stroke Mask ({width} px)"),
                                op,
                                None,
                            ));
                        }
                        return Ok(());
                    }
                }
                let idx = self.writable_active_layer_index()?;
                let canvas = canvas_rect(self.canvas_width, self.canvas_height);
                let op = MaskedPixelWriter::new(&self.layers[idx], Some(&ring_mask), canvas)
                    .apply(move |_, _, old| source_over(old, c))
                    .map_err(|_| ("unsupported_layer_kind", "not a raster layer".to_owned()))?;
                if let Some(op) = op {
                    self.apply_history_op(&op, true);
                    self.push_history(HistoryRecord::new(
                        format!("Stroke Selection ({width} px)"),
                        op,
                        None,
                    ));
                }
            }
            EditorCommand::LayerViaCopy => self.layer_via(new_layer_id, false)?,
            EditorCommand::LayerViaCut => self.layer_via(new_layer_id, true)?,
            EditorCommand::CropToSelection => self.crop_to_selection()?,
            EditorCommand::AddMaskFromSelection { layer_id } => {
                let sel = self.require_selection()?;
                let layer = self
                    .layers
                    .iter()
                    .find(|l| l.meta.id == *layer_id)
                    .ok_or(("layer_not_found", "layer not found".to_owned()))?;
                if layer.mask.is_some() {
                    return Err((
                        "layer_has_mask",
                        format!("layer '{}' already has a mask", layer.meta.name),
                    ));
                }
                let mask = sel.to_layer_mask(layer.meta.mask_offset_x, layer.meta.mask_offset_y);
                let op = HistoryOp::SetLayerMask {
                    layer_id: *layer_id,
                    old_mask: None,
                    new_mask: Some(mask),
                    old_enabled: layer.meta.mask_enabled,
                    new_enabled: true,
                };
                let label = format!("Add Mask from Selection '{}'", layer.meta.name);
                self.apply_history_op(&op, true);
                self.push_history(HistoryRecord::new(label, op, None));
            }
            _ => {
                return Err(("invalid_command", "not a selection command".to_owned()));
            }
        }
        Ok(())
    }

    fn apply_shape(&mut self, shape: Option<SelectionMask>, mode: SelectionMode, label: &str) {
        let (w, h) = (self.canvas_width, self.canvas_height);
        let new = match shape {
            Some(shape) => SelectionMask::combine(self.selection.as_ref(), shape, mode, w, h),
            None if mode == SelectionMode::Replace => None,
            None => return,
        };
        self.commit_selection(new, label);
    }
}

/// Paints a grayscale value `val` into a cloned `TiledMask` (in canvas coordinates mapped via
/// `(mask_off_x, mask_off_y)`), weighted by `selection` alpha if present, or filling the whole
/// canvas `[0..canvas_w, 0..canvas_h]` when `selection` is `None`. Returns `(new_mask, changed)`.
fn paint_value_into_mask(
    mask: &TiledMask,
    mask_off_x: i32,
    mask_off_y: i32,
    canvas_w: u32,
    canvas_h: u32,
    selection: Option<&SelectionMask>,
    val: u8,
) -> (TiledMask, bool) {
    let canvas = canvas_rect(canvas_w, canvas_h);
    let region = match selection {
        Some(sel) => match sel.bounds_px().and_then(|b| rect_isect(b, canvas)) {
            Some(r) => r,
            None => return (mask.clone(), false),
        },
        None => canvas,
    };
    if region[0] >= region[2] || region[1] >= region[3] {
        return (mask.clone(), false);
    }
    let mut out = mask.clone();
    let default_v = out.default_value();
    let local = shift_rect(region, -mask_off_x, -mask_off_y);
    let mut reader = selection.map(SelectionReader::new);
    let mut any_changed = false;

    for coord in tiles_in_rect(local) {
        let tr = tile_rect(coord);
        let Some(sub) = rect_isect(tr, local) else {
            continue;
        };
        if let Some(sel) = selection
            && !sel.may_overlap(shift_rect(sub, mask_off_x, mask_off_y))
        {
            continue;
        }
        let existing = out.get_tile(coord);
        let mut buf: Option<Vec<u8>> = None;
        for ly in sub[1]..sub[3] {
            let cy = ly.wrapping_add(mask_off_y);
            let row = ((ly - tr[1]) as usize) * TSU;
            for lx in sub[0]..sub[2] {
                let cx = lx.wrapping_add(mask_off_x);
                let s = match reader.as_mut() {
                    Some(r) => r.get(cx, cy),
                    None => 255,
                };
                if s == 0 {
                    continue;
                }
                let off = row + (lx - tr[0]) as usize;
                let old_v = match (&buf, existing) {
                    (Some(b), _) => b[off],
                    (None, Some(e)) => e.data[off],
                    (None, None) => default_v,
                };
                let new_v = if s == 255 {
                    val
                } else {
                    ((u32::from(old_v) * u32::from(255 - s) + u32::from(val) * u32::from(s) + 127)
                        / 255) as u8
                };
                if new_v == old_v {
                    continue;
                }
                let b = buf.get_or_insert_with(|| match existing {
                    Some(e) => (*e.data).clone(),
                    None => vec![default_v; CPU_TILE_MASK_BYTES],
                });
                b[off] = new_v;
            }
        }
        if let Some(b) = buf {
            any_changed = true;
            out.set_tile_bytes(coord, b);
        }
    }
    (out, any_changed)
}
