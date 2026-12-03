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

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use editor_protocol::{EditorCommand, LayerId, SelectionMode, SelectionSummary};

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

    /// Selection from the layer's alpha channel (canvas coordinates, clipped to the canvas).
    pub fn from_layer_alpha(layer: &Layer, w: u32, h: u32) -> Option<Self> {
        let surf = layer.raster_surface()?;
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
        let (nw, nh) = ((b[2] - b[0]) as u32, (b[3] - b[1]) as u32);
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
            shift_x: -b[0],
            shift_y: -b[1],
            old_guides: self.guides.clone(),
            new_guides,
            old_selection: self.selection.clone(),
        };
        self.apply_history_op(&op, true);
        self.push_history(HistoryRecord::new(
            format!("Crop to Selection {nw}×{nh}"),
            op,
            None,
        ));
        Ok(())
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
            EditorCommand::OffsetSelection { dx, dy } => {
                let sel = self.require_selection()?;
                if *dx == 0 && *dy == 0 {
                    return Ok(());
                }
                let moved = sel.offset(*dx, *dy, w, h);
                self.commit_selection(moved, "Move Selection");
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
                self.paint_selection(
                    format!("Fill #{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
                    move |_, _, old| source_over(old, c),
                )?;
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
