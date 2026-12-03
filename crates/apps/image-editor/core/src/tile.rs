//! Sparse Copy-on-Write (`CoW`) `256×256` CPU tile storage (`TiledSurface` & `TiledMask`).
//!
//! Design invariants:
//! - Empty / all-transparent raster layers allocate **0** tiles (`0` bytes) regardless of canvas size.
//! - Duplicating a layer clones `HashMap<TileCoord, TileEntry>` via `Arc::clone` — **0** pixel bytes copied.
//! - Mutating a shared tile detaches only that `256 KiB` tile via `Arc::make_mut`.
//! - Signed tile coordinates `(tx, ty)` with Euclidean division (`div_euclid` / `rem_euclid`) support
//!   arbitrary negative layer offsets without overflow or panics.
//! - Tiles whose alpha channel becomes all `0` (or mask tiles equal to `default_value`) are trimmed
//!   automatically to preserve sparsity.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const CPU_TILE_SIZE: u32 = 256;
pub const CPU_TILE_SIZE_I64: i64 = CPU_TILE_SIZE as i64;
pub const CPU_TILE_PIXELS: usize = (CPU_TILE_SIZE as usize) * (CPU_TILE_SIZE as usize);
pub const CPU_TILE_RGBA_BYTES: usize = CPU_TILE_PIXELS * 4;
pub const CPU_TILE_MASK_BYTES: usize = CPU_TILE_PIXELS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

impl TileCoord {
    pub const fn new(tx: i32, ty: i32) -> Self {
        Self { tx, ty }
    }
}

/// Maps a signed pixel coordinate `(px, py)` to its `256×256` tile coordinate and local `(lx, ly)` in `0..256`.
#[inline]
pub fn pixel_to_tile(px: i64, py: i64) -> (TileCoord, usize, usize) {
    let tx = px.div_euclid(CPU_TILE_SIZE_I64);
    let ty = py.div_euclid(CPU_TILE_SIZE_I64);
    let lx = px.rem_euclid(CPU_TILE_SIZE_I64) as usize;
    let ly = py.rem_euclid(CPU_TILE_SIZE_I64) as usize;
    let tx_i32 = tx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let ty_i32 = ty.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (TileCoord::new(tx_i32, ty_i32), lx, ly)
}

#[derive(Debug, Clone)]
pub struct TileEntry {
    pub data: Arc<Vec<u8>>,
    pub revision: u64,
}

impl TileEntry {
    pub fn new_zeroed(revision: u64) -> Self {
        Self {
            data: Arc::new(vec![0u8; CPU_TILE_RGBA_BYTES]),
            revision,
        }
    }

    pub fn from_bytes(bytes: Vec<u8>, revision: u64) -> Self {
        debug_assert_eq!(bytes.len(), CPU_TILE_RGBA_BYTES);
        Self {
            data: Arc::new(bytes),
            revision,
        }
    }

    #[inline]
    pub fn ptr_id(&self) -> usize {
        Arc::as_ptr(&self.data) as usize
    }

    pub fn is_all_transparent(&self) -> bool {
        self.data.as_chunks::<4>().0.iter().all(|px| px[3] == 0)
    }
}

#[derive(Debug, Clone)]
pub struct TiledSurface {
    tiles: HashMap<TileCoord, TileEntry>,
    next_tile_rev: u64,
    content_revision: u64,
    /// Tight non-transparent pixel bounding box `[min_x, min_y, max_x_excl, max_y_excl]` in
    /// layer-local coordinates (maintained incrementally so `bounds_px()` is O(1) and never
    /// over-reports up to +255 px to 256×256 tile boundaries).
    pixel_bounds: Option<[i32; 4]>,
}

impl Default for TiledSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl TiledSurface {
    pub fn new() -> Self {
        Self {
            tiles: HashMap::new(),
            next_tile_rev: 1,
            content_revision: 1,
            pixel_bounds: None,
        }
    }

    /// Build a sparse `TiledSurface` from a straight RGBA8 buffer of size `width × height`.
    /// Any `256×256` tile whose alpha channel is all `0` is omitted (0 bytes allocated).
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8]) -> Self {
        let mut surf = Self::new();
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || rgba.len() < expected {
            return surf;
        }
        let tiles_x = width.div_ceil(CPU_TILE_SIZE);
        let tiles_y = height.div_ceil(CPU_TILE_SIZE);
        let src_stride = (width as usize) * 4;
        let tile_stride = (CPU_TILE_SIZE as usize) * 4;

        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        for ty in 0..tiles_y {
            let py0 = ty * CPU_TILE_SIZE;
            let copy_h = (height - py0).min(CPU_TILE_SIZE) as usize;
            for tx in 0..tiles_x {
                let px0 = tx * CPU_TILE_SIZE;
                let copy_w = (width - px0).min(CPU_TILE_SIZE) as usize;
                let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
                let mut has_alpha = false;
                for row in 0..copy_h {
                    let src_off = ((py0 as usize) + row) * src_stride + (px0 as usize) * 4;
                    let dst_off = row * tile_stride;
                    let row_bytes = copy_w * 4;
                    let src_slice = &rgba[src_off..src_off + row_bytes];
                    let chunks = src_slice.as_chunks::<4>().0;
                    let first_nz = chunks.iter().position(|p| p[3] != 0);
                    if let Some(first) = first_nz {
                        has_alpha = true;
                        let last = chunks.iter().rposition(|p| p[3] != 0).unwrap_or(first);
                        let gy = (py0 as i32) + (row as i32);
                        let gx0 = (px0 as i32) + (first as i32);
                        let gx1 = (px0 as i32) + (last as i32) + 1;
                        min_x = min_x.min(gx0);
                        min_y = min_y.min(gy);
                        max_x = max_x.max(gx1);
                        max_y = max_y.max(gy + 1);
                    }
                    buf[dst_off..dst_off + row_bytes].copy_from_slice(src_slice);
                }
                if has_alpha {
                    let rev = surf.alloc_tile_rev();
                    surf.tiles.insert(
                        TileCoord::new(tx as i32, ty as i32),
                        TileEntry::from_bytes(buf, rev),
                    );
                }
            }
        }
        if min_x < max_x && min_y < max_y {
            surf.pixel_bounds = Some([min_x, min_y, max_x, max_y]);
        }
        surf.content_revision += 1;
        surf
    }

    fn alloc_tile_rev(&mut self) -> u64 {
        let rev = self.next_tile_rev;
        self.next_tile_rev += 1;
        rev
    }

    /// Builds a sparse surface from pre-rendered `256×256` RGBA8 tile buffers (all-transparent
    /// buffers are skipped). Pixel bounds are computed once.
    pub fn from_tile_buffers(buffers: Vec<(TileCoord, Vec<u8>)>) -> Self {
        let mut surf = Self::new();
        for (coord, buf) in buffers {
            if buf.len() != CPU_TILE_RGBA_BYTES {
                continue;
            }
            let rev = surf.alloc_tile_rev();
            let entry = TileEntry::from_bytes(buf, rev);
            if !entry.is_all_transparent() {
                surf.tiles.insert(coord, entry);
            }
        }
        surf.recompute_pixel_bounds();
        surf.content_revision += 1;
        surf
    }

    #[inline]
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    #[inline]
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    #[inline]
    pub fn tiles(&self) -> &HashMap<TileCoord, TileEntry> {
        &self.tiles
    }

    #[inline]
    pub fn get_tile(&self, coord: TileCoord) -> Option<&TileEntry> {
        self.tiles.get(&coord)
    }

    pub fn collect_unique_ptrs(&self, seen: &mut HashSet<usize>) {
        for entry in self.tiles.values() {
            seen.insert(entry.ptr_id());
        }
    }

    #[inline]
    pub fn get_pixel(&self, lx: i64, ly: i64) -> [u8; 4] {
        let (coord, x, y) = pixel_to_tile(lx, ly);
        let Some(entry) = self.tiles.get(&coord) else {
            return [0, 0, 0, 0];
        };
        let off = (y * (CPU_TILE_SIZE as usize) + x) * 4;
        [
            entry.data[off],
            entry.data[off + 1],
            entry.data[off + 2],
            entry.data[off + 3],
        ]
    }

    /// Sets a single pixel using Copy-on-Write (`Arc::make_mut`), trimming the tile if all alpha == 0.
    pub fn set_pixel(&mut self, lx: i64, ly: i64, rgba: [u8; 4]) {
        let (coord, x, y) = pixel_to_tile(lx, ly);
        if rgba[3] == 0 && !self.tiles.contains_key(&coord) {
            return;
        }
        let rev = self.alloc_tile_rev();
        let entry = self
            .tiles
            .entry(coord)
            .or_insert_with(|| TileEntry::new_zeroed(rev));
        let buf = Arc::make_mut(&mut entry.data);
        let off = (y * (CPU_TILE_SIZE as usize) + x) * 4;
        buf[off..off + 4].copy_from_slice(&rgba);
        entry.revision = rev;
        if rgba[3] == 0 && entry.is_all_transparent() {
            self.tiles.remove(&coord);
        }
        let px = lx.clamp(i64::from(i32::MIN), i64::from(i32::MAX - 1)) as i32;
        let py = ly.clamp(i64::from(i32::MIN), i64::from(i32::MAX - 1)) as i32;
        if rgba[3] != 0 {
            self.expand_pixel_bounds([px, py, px.saturating_add(1), py.saturating_add(1)]);
        } else if let Some([bx0, by0, bx1, by1]) = self.pixel_bounds
            && (px == bx0 || px + 1 == bx1 || py == by0 || py + 1 == by1)
        {
            self.recompute_pixel_bounds();
        }
        self.content_revision += 1;
    }

    /// Directly replaces or removes a tile entry (used by tile-delta Undo/Redo).
    pub fn set_tile(&mut self, coord: TileCoord, entry: Option<TileEntry>) {
        match entry {
            Some(e) if !e.is_all_transparent() => {
                self.tiles.insert(coord, e);
            }
            _ => {
                self.tiles.remove(&coord);
            }
        }
        self.recompute_pixel_bounds();
        self.content_revision += 1;
    }

    /// Returns a mutable CoW pixel buffer for `coord`, allocating a zeroed tile if absent
    /// and bumping its tile revision. Caller must call `expand_bounds_and_bump` or
    /// `trim_transparent_tiles` after batch mutations.
    pub(crate) fn get_or_create_tile_mut(&mut self, coord: TileCoord) -> &mut Vec<u8> {
        let rev = self.alloc_tile_rev();
        let entry = self
            .tiles
            .entry(coord)
            .or_insert_with(|| TileEntry::new_zeroed(rev));
        entry.revision = rev;
        Arc::make_mut(&mut entry.data)
    }

    pub(crate) fn expand_bounds_and_bump(&mut self, rect: Option<[i32; 4]>) {
        if let Some(r) = rect {
            self.expand_pixel_bounds(r);
        }
        self.content_revision += 1;
    }

    pub(crate) fn trim_transparent_tiles(&mut self, coords: impl IntoIterator<Item = TileCoord>) {
        for coord in coords {
            if let Some(entry) = self.tiles.get(&coord)
                && entry.is_all_transparent()
            {
                self.tiles.remove(&coord);
            }
        }
        self.recompute_pixel_bounds();
        self.content_revision += 1;
    }

    /// Fills a layer-local rectangle with a solid straight RGBA8 color (CoW per touched tile).
    pub fn fill_rect(&mut self, x0: i32, y0: i32, width: u32, height: u32, rgba: [u8; 4]) {
        if width == 0 || height == 0 {
            return;
        }
        let x1 = i64::from(x0) + i64::from(width);
        let y1 = i64::from(y0) + i64::from(height);
        let tx0 = i64::from(x0).div_euclid(CPU_TILE_SIZE_I64);
        let ty0 = i64::from(y0).div_euclid(CPU_TILE_SIZE_I64);
        let tx1 = (x1 - 1).div_euclid(CPU_TILE_SIZE_I64);
        let ty1 = (y1 - 1).div_euclid(CPU_TILE_SIZE_I64);

        for ty in ty0..=ty1 {
            let tile_y0 = ty * CPU_TILE_SIZE_I64;
            let row_start = (i64::from(y0).max(tile_y0) - tile_y0) as usize;
            let row_end = (y1.min(tile_y0 + CPU_TILE_SIZE_I64) - tile_y0) as usize;
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx as i32, ty as i32);
                if rgba[3] == 0 && !self.tiles.contains_key(&coord) {
                    continue;
                }
                let tile_x0 = tx * CPU_TILE_SIZE_I64;
                let col_start = (i64::from(x0).max(tile_x0) - tile_x0) as usize;
                let col_end = (x1.min(tile_x0 + CPU_TILE_SIZE_I64) - tile_x0) as usize;

                let rev = self.alloc_tile_rev();
                let entry = self
                    .tiles
                    .entry(coord)
                    .or_insert_with(|| TileEntry::new_zeroed(rev));
                let buf = Arc::make_mut(&mut entry.data);
                for row in row_start..row_end {
                    let row_off = row * (CPU_TILE_SIZE as usize) * 4;
                    for col in col_start..col_end {
                        let off = row_off + col * 4;
                        buf[off..off + 4].copy_from_slice(&rgba);
                    }
                }
                entry.revision = rev;
                if rgba[3] == 0 && entry.is_all_transparent() {
                    self.tiles.remove(&coord);
                }
            }
        }
        if rgba[3] != 0 {
            let rx1 = x0.saturating_add(width.min(i32::MAX as u32) as i32);
            let ry1 = y0.saturating_add(height.min(i32::MAX as u32) as i32);
            self.expand_pixel_bounds([x0, y0, rx1, ry1]);
        } else {
            self.recompute_pixel_bounds();
        }
        self.content_revision += 1;
    }

    fn expand_pixel_bounds(&mut self, rect: [i32; 4]) {
        self.pixel_bounds = match self.pixel_bounds {
            Some([ax0, ay0, ax1, ay1]) => Some([
                ax0.min(rect[0]),
                ay0.min(rect[1]),
                ax1.max(rect[2]),
                ay1.max(rect[3]),
            ]),
            None => Some(rect),
        };
    }

    /// Recomputes tight pixel bounds by scanning ONLY the outermost perimeter tiles
    /// (`min_tx`, `max_tx`, `min_ty`, `max_ty`) — never touching interior tiles.
    fn recompute_pixel_bounds(&mut self) {
        if self.tiles.is_empty() {
            self.pixel_bounds = None;
            return;
        }
        let mut min_tx = i32::MAX;
        let mut max_tx = i32::MIN;
        let mut min_ty = i32::MAX;
        let mut max_ty = i32::MIN;
        for c in self.tiles.keys() {
            min_tx = min_tx.min(c.tx);
            max_tx = max_tx.max(c.tx);
            min_ty = min_ty.min(c.ty);
            max_ty = max_ty.max(c.ty);
        }

        let side = CPU_TILE_SIZE as usize;
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;

        for (&coord, entry) in &self.tiles {
            let on_left = coord.tx == min_tx;
            let on_right = coord.tx == max_tx;
            let on_top = coord.ty == min_ty;
            let on_bottom = coord.ty == max_ty;
            if !(on_left || on_right || on_top || on_bottom) {
                continue;
            }
            let tx0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
            let ty0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
            let data = entry.data.as_slice();
            for row in 0..side {
                let row_slice = &data[row * side * 4..(row + 1) * side * 4];
                let chunks = row_slice.as_chunks::<4>().0;
                if let Some(first) = chunks.iter().position(|p| p[3] != 0) {
                    let gy = ty0.saturating_add(row as i32);
                    if on_top {
                        min_y = min_y.min(gy);
                    }
                    if on_bottom {
                        max_y = max_y.max(gy.saturating_add(1));
                    }
                    if on_left {
                        min_x = min_x.min(tx0.saturating_add(first as i32));
                    }
                    if on_right {
                        let last = chunks.iter().rposition(|p| p[3] != 0).unwrap_or(first);
                        max_x = max_x.max(tx0.saturating_add((last as i32) + 1));
                    }
                }
            }
        }

        if min_x < max_x && min_y < max_y {
            self.pixel_bounds = Some([min_x, min_y, max_x, max_y]);
        } else {
            self.pixel_bounds = None;
        }
    }

    /// Tight non-transparent local pixel bounding box `[min_x, min_y, max_x_excl, max_y_excl]`,
    /// or `None` if empty.
    pub fn bounds_px(&self) -> Option<[i32; 4]> {
        self.pixel_bounds
    }

    /// Canvas-space bounding box `[min_x, min_y, max_x_excl, max_y_excl]` after applying `(offset_x, offset_y)`.
    pub fn canvas_bounds_px(&self, offset_x: i32, offset_y: i32) -> Option<[i32; 4]> {
        let [x0, y0, x1, y1] = self.bounds_px()?;
        Some([
            x0.saturating_add(offset_x),
            y0.saturating_add(offset_y),
            x1.saturating_add(offset_x),
            y1.saturating_add(offset_y),
        ])
    }

    /// Generates a compact square RGBA8 thumbnail (`thumb_size × thumb_size`) representing this
    /// layer's content projected into the document canvas `[0..canvas_w, 0..canvas_h]`.
    pub fn render_thumbnail(
        &self,
        thumb_size: u32,
        canvas_w: u32,
        canvas_h: u32,
        offset_x: i32,
        offset_y: i32,
    ) -> Vec<u8> {
        let ts = thumb_size.max(1) as usize;
        let mut out = vec![0u8; ts * ts * 4];
        if self.tiles.is_empty() || canvas_w == 0 || canvas_h == 0 {
            return out;
        }
        let scale = (f64::from(canvas_w) / ts as f64).max(f64::from(canvas_h) / ts as f64);
        let draw_w = ((f64::from(canvas_w) / scale).round() as usize).clamp(1, ts);
        let draw_h = ((f64::from(canvas_h) / scale).round() as usize).clamp(1, ts);
        let pad_x = (ts - draw_w) / 2;
        let pad_y = (ts - draw_h) / 2;

        for ty in 0..draw_h {
            let cy = (((ty as f64 + 0.5) / draw_h as f64) * f64::from(canvas_h)).floor() as i64;
            let ly = cy - i64::from(offset_y);
            for tx in 0..draw_w {
                let cx = (((tx as f64 + 0.5) / draw_w as f64) * f64::from(canvas_w)).floor() as i64;
                let lx = cx - i64::from(offset_x);
                let px = self.get_pixel(lx, ly);
                if px[3] != 0 {
                    let off = ((pad_y + ty) * ts + (pad_x + tx)) * 4;
                    out[off..off + 4].copy_from_slice(&px);
                }
            }
        }
        out
    }

    /// Exports the non-empty layer-local pixel bounding rectangle as tight straight RGBA8
    /// `(origin_x, origin_y, width, height, rgba8)` for OS/internal clipboard copy.
    pub fn to_bounded_rgba8(&self) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        let tile_side = CPU_TILE_SIZE as usize;
        for (&coord, entry) in &self.tiles {
            let tx0 = i64::from(coord.tx) * CPU_TILE_SIZE_I64;
            let ty0 = i64::from(coord.ty) * CPU_TILE_SIZE_I64;
            for py_local in 0..tile_side {
                let row_off = py_local * tile_side * 4;
                for px_local in 0..tile_side {
                    if entry.data[row_off + px_local * 4 + 3] != 0 {
                        let gx = i32::try_from(tx0 + px_local as i64).ok()?;
                        let gy = i32::try_from(ty0 + py_local as i64).ok()?;
                        min_x = min_x.min(gx);
                        min_y = min_y.min(gy);
                        max_x = max_x.max(gx.saturating_add(1));
                        max_y = max_y.max(gy.saturating_add(1));
                    }
                }
            }
        }
        if min_x >= max_x || min_y >= max_y {
            return None;
        }
        let (bx0, by0, bx1, by1) = (min_x, min_y, max_x, max_y);
        let w = u32::try_from(bx1.saturating_sub(bx0)).ok()?;
        let h = u32::try_from(by1.saturating_sub(by0)).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let byte_len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        let mut out = vec![0u8; byte_len];
        for (&coord, entry) in &self.tiles {
            let tx0 = i64::from(coord.tx) * CPU_TILE_SIZE_I64;
            let ty0 = i64::from(coord.ty) * CPU_TILE_SIZE_I64;
            let rx0 = tx0.max(i64::from(bx0));
            let rx1 = (tx0 + CPU_TILE_SIZE_I64).min(i64::from(bx1));
            let ry0 = ty0.max(i64::from(by0));
            let ry1 = (ty0 + CPU_TILE_SIZE_I64).min(i64::from(by1));
            if rx0 >= rx1 || ry0 >= ry1 {
                continue;
            }
            let copy_w = (rx1 - rx0) as usize;
            for py in ry0..ry1 {
                let src_row = (py - ty0) as usize;
                let src_col = (rx0 - tx0) as usize;
                let dst_row = (py - i64::from(by0)) as usize;
                let dst_col = (rx0 - i64::from(bx0)) as usize;
                let src_off = (src_row * (CPU_TILE_SIZE as usize) + src_col) * 4;
                let dst_off = (dst_row * (w as usize) + dst_col) * 4;
                out[dst_off..dst_off + copy_w * 4]
                    .copy_from_slice(&entry.data[src_off..src_off + copy_w * 4]);
            }
        }
        Some((bx0, by0, w, h, out))
    }
}

#[derive(Debug, Clone)]
pub struct MaskTileEntry {
    pub data: Arc<Vec<u8>>,
    pub revision: u64,
}

impl MaskTileEntry {
    pub fn new_filled(val: u8, revision: u64) -> Self {
        Self {
            data: Arc::new(vec![val; CPU_TILE_MASK_BYTES]),
            revision,
        }
    }

    #[inline]
    pub fn ptr_id(&self) -> usize {
        Arc::as_ptr(&self.data) as usize
    }

    pub fn is_all_equal(&self, val: u8) -> bool {
        self.data.iter().all(|&b| b == val)
    }
}

/// Sparse `256×256` 8-bit alpha mask (`255` = revealed, `0` = hidden).
/// Creating a Reveal-All or Hide-All mask allocates **0 bytes** until modified.
#[derive(Debug, Clone)]
pub struct TiledMask {
    default_value: u8,
    tiles: HashMap<TileCoord, MaskTileEntry>,
    next_tile_rev: u64,
    content_revision: u64,
}

impl TiledMask {
    pub fn reveal_all() -> Self {
        Self {
            default_value: 255,
            tiles: HashMap::new(),
            next_tile_rev: 1,
            content_revision: 1,
        }
    }

    pub fn hide_all() -> Self {
        Self {
            default_value: 0,
            tiles: HashMap::new(),
            next_tile_rev: 1,
            content_revision: 1,
        }
    }

    /// Empty sparse mask whose unallocated tiles read as `default_value`.
    pub fn with_default(default_value: u8) -> Self {
        Self {
            default_value,
            tiles: HashMap::new(),
            next_tile_rev: 1,
            content_revision: 1,
        }
    }

    /// Builds a sparse `TiledMask` from the R channel of a tightly-packed `width × height` RGBA8
    /// buffer, leaving out-of-bounds pixels in partial edge tiles at `default_value` and skipping
    /// tiles whose pixels all equal `default_value`.
    pub fn from_rgba8_r_with_default(
        width: u32,
        height: u32,
        default_value: u8,
        rgba: &[u8],
    ) -> Self {
        let mut mask = Self::with_default(default_value);
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || rgba.len() < expected {
            return mask;
        }
        let tiles_x = width.div_ceil(CPU_TILE_SIZE);
        let tiles_y = height.div_ceil(CPU_TILE_SIZE);
        let side = CPU_TILE_SIZE as usize;
        let w_usize = width as usize;

        for ty in 0..tiles_y {
            let py0 = ty * CPU_TILE_SIZE;
            let copy_h = (height - py0).min(CPU_TILE_SIZE) as usize;
            for tx in 0..tiles_x {
                let px0 = tx * CPU_TILE_SIZE;
                let copy_w = (width - px0).min(CPU_TILE_SIZE) as usize;
                let mut buf = vec![default_value; CPU_TILE_MASK_BYTES];
                let mut any_diff = false;
                for row in 0..copy_h {
                    let src_row_px = ((py0 as usize) + row) * w_usize + (px0 as usize);
                    let dst_row = row * side;
                    for col in 0..copy_w {
                        let v = rgba[(src_row_px + col) * 4];
                        if v != default_value {
                            any_diff = true;
                        }
                        buf[dst_row + col] = v;
                    }
                }
                if any_diff {
                    mask.set_tile_bytes(TileCoord::new(tx as i32, ty as i32), buf);
                }
            }
        }
        mask
    }

    /// Stores a full `256×256` tile buffer (dropped when every byte equals `default_value`).
    pub fn set_tile_bytes(&mut self, coord: TileCoord, bytes: Vec<u8>) {
        debug_assert_eq!(bytes.len(), CPU_TILE_MASK_BYTES);
        if bytes.iter().all(|&b| b == self.default_value) {
            self.tiles.remove(&coord);
        } else {
            let rev = self.next_tile_rev;
            self.next_tile_rev += 1;
            self.tiles.insert(
                coord,
                MaskTileEntry {
                    data: Arc::new(bytes),
                    revision: rev,
                },
            );
        }
        self.content_revision += 1;
    }

    /// Directly replaces or removes a mask tile entry (used by tile-delta Undo/Redo).
    pub fn set_tile(&mut self, coord: TileCoord, entry: Option<MaskTileEntry>) {
        match entry {
            Some(e) if !e.is_all_equal(self.default_value) => {
                self.tiles.insert(coord, e);
            }
            _ => {
                self.tiles.remove(&coord);
            }
        }
        self.content_revision += 1;
    }

    /// Returns a mutable CoW mask buffer for `coord`, allocating a default-filled tile if absent
    /// and bumping its tile revision.
    pub(crate) fn get_or_create_tile_mut(&mut self, coord: TileCoord) -> &mut Vec<u8> {
        let rev = self.next_tile_rev;
        self.next_tile_rev += 1;
        let default_v = self.default_value;
        let entry = self
            .tiles
            .entry(coord)
            .or_insert_with(|| MaskTileEntry::new_filled(default_v, rev));
        entry.revision = rev;
        Arc::make_mut(&mut entry.data)
    }

    pub(crate) fn trim_default_tiles(&mut self, coords: impl IntoIterator<Item = TileCoord>) {
        let default_v = self.default_value;
        for coord in coords {
            if let Some(entry) = self.tiles.get(&coord)
                && entry.is_all_equal(default_v)
            {
                self.tiles.remove(&coord);
            }
        }
        self.content_revision += 1;
    }

    pub(crate) fn bump_content_revision(&mut self) {
        self.content_revision += 1;
    }

    #[inline]
    pub fn default_value(&self) -> u8 {
        self.default_value
    }

    #[inline]
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    #[inline]
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    #[inline]
    pub fn tiles(&self) -> &HashMap<TileCoord, MaskTileEntry> {
        &self.tiles
    }

    #[inline]
    pub fn get_tile(&self, coord: TileCoord) -> Option<&MaskTileEntry> {
        self.tiles.get(&coord)
    }

    /// Tile-aligned local bounding box `[min_x, min_y, max_x_excl, max_y_excl]`, or `None` if no allocated tiles.
    pub fn bounds_px(&self) -> Option<[i32; 4]> {
        let mut iter = self.tiles.keys();
        let first = *iter.next()?;
        let mut min_tx = first.tx;
        let mut min_ty = first.ty;
        let mut max_tx = first.tx;
        let mut max_ty = first.ty;
        for c in iter {
            min_tx = min_tx.min(c.tx);
            min_ty = min_ty.min(c.ty);
            max_tx = max_tx.max(c.tx);
            max_ty = max_ty.max(c.ty);
        }
        let min_x = min_tx.saturating_mul(CPU_TILE_SIZE as i32);
        let min_y = min_ty.saturating_mul(CPU_TILE_SIZE as i32);
        let max_x = max_tx
            .saturating_add(1)
            .saturating_mul(CPU_TILE_SIZE as i32);
        let max_y = max_ty
            .saturating_add(1)
            .saturating_mul(CPU_TILE_SIZE as i32);
        Some([min_x, min_y, max_x, max_y])
    }

    pub fn collect_unique_ptrs(&self, seen: &mut HashSet<usize>) {
        for entry in self.tiles.values() {
            seen.insert(entry.ptr_id());
        }
    }

    #[inline]
    pub fn get_alpha(&self, lx: i64, ly: i64) -> u8 {
        let (coord, x, y) = pixel_to_tile(lx, ly);
        match self.tiles.get(&coord) {
            Some(entry) => entry.data[y * (CPU_TILE_SIZE as usize) + x],
            None => self.default_value,
        }
    }

    pub fn set_alpha(&mut self, lx: i64, ly: i64, val: u8) {
        let (coord, x, y) = pixel_to_tile(lx, ly);
        if val == self.default_value && !self.tiles.contains_key(&coord) {
            return;
        }
        let rev = self.next_tile_rev;
        self.next_tile_rev += 1;
        let default_v = self.default_value;
        let entry = self
            .tiles
            .entry(coord)
            .or_insert_with(|| MaskTileEntry::new_filled(default_v, rev));
        let buf = Arc::make_mut(&mut entry.data);
        buf[y * (CPU_TILE_SIZE as usize) + x] = val;
        entry.revision = rev;
        if val == default_v && entry.is_all_equal(default_v) {
            self.tiles.remove(&coord);
        }
        self.content_revision += 1;
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, width: u32, height: u32, val: u8) {
        if width == 0 || height == 0 {
            return;
        }
        let x1 = i64::from(x0) + i64::from(width);
        let y1 = i64::from(y0) + i64::from(height);
        let tx0 = i64::from(x0).div_euclid(CPU_TILE_SIZE_I64);
        let ty0 = i64::from(y0).div_euclid(CPU_TILE_SIZE_I64);
        let tx1 = (x1 - 1).div_euclid(CPU_TILE_SIZE_I64);
        let ty1 = (y1 - 1).div_euclid(CPU_TILE_SIZE_I64);
        let default_v = self.default_value;

        for ty in ty0..=ty1 {
            let tile_y0 = ty * CPU_TILE_SIZE_I64;
            let row_start = (i64::from(y0).max(tile_y0) - tile_y0) as usize;
            let row_end = (y1.min(tile_y0 + CPU_TILE_SIZE_I64) - tile_y0) as usize;
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx as i32, ty as i32);
                if val == default_v && !self.tiles.contains_key(&coord) {
                    continue;
                }
                let tile_x0 = tx * CPU_TILE_SIZE_I64;
                let col_start = (i64::from(x0).max(tile_x0) - tile_x0) as usize;
                let col_end = (x1.min(tile_x0 + CPU_TILE_SIZE_I64) - tile_x0) as usize;

                let rev = self.next_tile_rev;
                self.next_tile_rev += 1;
                let entry = self
                    .tiles
                    .entry(coord)
                    .or_insert_with(|| MaskTileEntry::new_filled(default_v, rev));
                let buf = Arc::make_mut(&mut entry.data);
                for row in row_start..row_end {
                    let row_off = row * (CPU_TILE_SIZE as usize);
                    buf[row_off + col_start..row_off + col_end].fill(val);
                }
                entry.revision = rev;
                if val == default_v && entry.is_all_equal(default_v) {
                    self.tiles.remove(&coord);
                }
            }
        }
        self.content_revision += 1;
    }

    /// Returns a new inverted `TiledMask` (`default_value = 255 - default_value`, every byte in
    /// allocated tiles flipped to `255 - b`, `content_revision` bumped). Empty masks stay 0-byte.
    pub fn inverted(&self) -> Self {
        let mut out = Self {
            default_value: 255 - self.default_value,
            tiles: HashMap::with_capacity(self.tiles.len()),
            next_tile_rev: self.next_tile_rev,
            content_revision: self.content_revision.saturating_add(1),
        };
        for (&coord, entry) in &self.tiles {
            let flipped: Vec<u8> = entry.data.iter().map(|&b| 255 - b).collect();
            let rev = out.next_tile_rev;
            out.next_tile_rev += 1;
            out.tiles.insert(
                coord,
                MaskTileEntry {
                    data: Arc::new(flipped),
                    revision: rev,
                },
            );
        }
        out
    }

    /// Renders a `thumb_size × thumb_size` RGBA8 opaque grayscale image (`[v, v, v, 255]`)
    /// mapping canvas coordinates `[0..canvas_w, 0..canvas_h]` into the thumbnail.
    pub fn render_thumbnail(
        &self,
        thumb_size: u32,
        canvas_w: u32,
        canvas_h: u32,
        offset_x: i32,
        offset_y: i32,
    ) -> Vec<u8> {
        let ts = thumb_size.max(1) as usize;
        let mut out = vec![0u8; ts * ts * 4];
        if canvas_w == 0 || canvas_h == 0 {
            return out;
        }
        let scale = (f64::from(canvas_w) / ts as f64).max(f64::from(canvas_h) / ts as f64);
        let draw_w = ((f64::from(canvas_w) / scale).round() as usize).clamp(1, ts);
        let draw_h = ((f64::from(canvas_h) / scale).round() as usize).clamp(1, ts);
        let pad_x = (ts - draw_w) / 2;
        let pad_y = (ts - draw_h) / 2;

        for ty in 0..draw_h {
            let cy = (((ty as f64 + 0.5) / draw_h as f64) * f64::from(canvas_h)).floor() as i64;
            let ly = cy - i64::from(offset_y);
            for tx in 0..draw_w {
                let cx = (((tx as f64 + 0.5) / draw_w as f64) * f64::from(canvas_w)).floor() as i64;
                let lx = cx - i64::from(offset_x);
                let v = self.get_alpha(lx, ly);
                let off = ((pad_y + ty) * ts + (pad_x + tx)) * 4;
                out[off] = v;
                out[off + 1] = v;
                out[off + 2] = v;
                out[off + 3] = 255;
            }
        }
        out
    }

    /// Samples the mask over `[0..canvas_w, 0..canvas_h]` downscaled proportionally to fit `max_dim`
    /// (at least `1×1`). When `rubylith == false`, writes opaque grayscale `[v, v, v, 255]`; when
    /// `rubylith == true`, writes red overlay `[220, 32, 32, ((255 - v) * 130 / 255) as u8]`.
    pub fn sample_canvas_preview_rgba(
        &self,
        canvas_w: u32,
        canvas_h: u32,
        offset_x: i32,
        offset_y: i32,
        max_dim: u32,
        rubylith: bool,
    ) -> (u32, u32, Vec<u8>) {
        if canvas_w == 0 || canvas_h == 0 || max_dim == 0 {
            return (0, 0, Vec::new());
        }
        let max_side = canvas_w.max(canvas_h);
        let scale = (max_side as f32 / max_dim as f32).max(1.0);
        let tw = ((canvas_w as f32 / scale).round() as u32).clamp(1, max_dim);
        let th = ((canvas_h as f32 / scale).round() as u32).clamp(1, max_dim);
        let mut out = vec![0u8; (tw as usize) * (th as usize) * 4];
        let sx = canvas_w as f32 / tw as f32;
        let sy = canvas_h as f32 / th as f32;
        let max_x = i64::from(canvas_w - 1);
        let max_y = i64::from(canvas_h - 1);

        for py in 0..th {
            let cy = (((py as f32 + 0.5) * sy).floor() as i64).clamp(0, max_y);
            let ly = cy - i64::from(offset_y);
            let row_off = (py as usize) * (tw as usize) * 4;
            for px in 0..tw {
                let cx = (((px as f32 + 0.5) * sx).floor() as i64).clamp(0, max_x);
                let lx = cx - i64::from(offset_x);
                let v = self.get_alpha(lx, ly);
                let off = row_off + (px as usize) * 4;
                if rubylith {
                    out[off] = 220;
                    out[off + 1] = 32;
                    out[off + 2] = 32;
                    out[off + 3] = ((u16::from(255 - v) * 130) / 255) as u8;
                } else {
                    out[off] = v;
                    out[off + 1] = v;
                    out[off + 2] = v;
                    out[off + 3] = 255;
                }
            }
        }
        (tw, th, out)
    }
}
