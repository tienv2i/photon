//! Incremental CPU Tile Compositor, bounded LRU `256×256` Composite Tile Cache,
//! LOD pyramid math, and `512×512` padded GPU tile bridge (`510×510` content + `1 px` guard border).
//!
//! Pure Rust (zero GUI / `egui` / OpenGL dependencies) so it can run deterministically on a
//! background compositor thread or in headless unit/benchmark tests.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use editor_protocol::DocumentId;

use crate::document::EditorDocument;
use crate::tile::{CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord};

/// GPU tile geometry mirrored from `comp-egui-viewport` (`512×512` = `510×510` + `1 px` guard).
pub const GPU_TILE_SIZE_PX: u32 = 512;
pub const GPU_TILE_GUARD_PX: u32 = 1;
pub const GPU_TILE_CONTENT_PX: u32 = GPU_TILE_SIZE_PX - 2 * GPU_TILE_GUARD_PX;

/// Maximum side length for the base overview texture (`<= 1024 px`).
pub const OVERVIEW_MAX_SIDE_PX: u32 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompositeTileKey {
    pub doc_id: DocumentId,
    pub coord: TileCoord,
}

#[derive(Debug, Clone)]
pub struct PaddedGpuTileData {
    pub content_width: u32,
    pub content_height: u32,
    /// Tightly packed `512 × 512 × 4` Straight RGBA8 buffer with `1 px` clamped guard border.
    pub rgba8: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct OverviewSubrectData {
    pub pos: [usize; 2],
    pub size: [u32; 2],
    pub rgba8: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CpuCompositeStats {
    pub cached_tiles: usize,
    pub cached_bytes: u64,
    pub max_bytes: u64,
    pub hits: u64,
    pub misses: u64,
    pub tiles_computed: u64,
    pub last_composite_ms: f64,
}

/// Bounded LRU cache of composited `256×256` RGBA8 canvas tiles.
///
/// Keyed by `(DocumentId, TileCoord)` and invalidated selectively from `EditorDocument::dirty_tiles`,
/// so untouched tiles remain valid across edits, and metadata-only ops (`RenameLayer`, etc.) or
/// pan/zoom perform **0 recomposites**.
pub struct CpuCompositeCache {
    tiles: HashMap<CompositeTileKey, Arc<Vec<u8>>>,
    lru: VecDeque<CompositeTileKey>,
    max_tiles: usize,
    max_bytes: u64,
    hits: u64,
    misses: u64,
    tiles_computed: u64,
    last_composite_ms: f64,
}

impl CpuCompositeCache {
    pub fn new(max_bytes: u64) -> Self {
        let tile_bytes = CPU_TILE_RGBA_BYTES as u64;
        let max_tiles = ((max_bytes / tile_bytes) as usize).max(16);
        Self {
            tiles: HashMap::new(),
            lru: VecDeque::new(),
            max_tiles,
            max_bytes: (max_tiles as u64) * tile_bytes,
            hits: 0,
            misses: 0,
            tiles_computed: 0,
            last_composite_ms: 0.0,
        }
    }

    pub fn set_budget_bytes(&mut self, max_bytes: u64) {
        let tile_bytes = CPU_TILE_RGBA_BYTES as u64;
        self.max_tiles = ((max_bytes / tile_bytes) as usize).max(16);
        self.max_bytes = (self.max_tiles as u64) * tile_bytes;
        self.enforce_budget();
    }

    pub fn stats(&self) -> CpuCompositeStats {
        CpuCompositeStats {
            cached_tiles: self.tiles.len(),
            cached_bytes: (self.tiles.len() as u64) * (CPU_TILE_RGBA_BYTES as u64),
            max_bytes: self.max_bytes,
            hits: self.hits,
            misses: self.misses,
            tiles_computed: self.tiles_computed,
            last_composite_ms: self.last_composite_ms,
        }
    }

    pub fn cached_tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn cached_bytes(&self) -> u64 {
        (self.tiles.len() as u64) * (CPU_TILE_RGBA_BYTES as u64)
    }

    pub fn contains(&self, doc_id: DocumentId, coord: TileCoord) -> bool {
        self.tiles.contains_key(&CompositeTileKey { doc_id, coord })
    }

    /// Invalidate only the specified `256×256` tiles of `doc_id`.
    pub fn invalidate_tiles(&mut self, doc_id: DocumentId, coords: &[TileCoord]) -> usize {
        let mut removed = 0usize;
        for &coord in coords {
            let key = CompositeTileKey { doc_id, coord };
            if self.tiles.remove(&key).is_some() {
                removed += 1;
            }
        }
        if removed > 0 {
            self.lru.retain(|k| self.tiles.contains_key(k));
        }
        removed
    }

    /// Remove all cached composite tiles belonging to `doc_id` (e.g. on resize or close).
    pub fn evict_document(&mut self, doc_id: DocumentId) -> usize {
        let before = self.tiles.len();
        self.tiles.retain(|k, _| k.doc_id != doc_id);
        let removed = before.saturating_sub(self.tiles.len());
        if removed > 0 {
            self.lru.retain(|k| k.doc_id != doc_id);
        }
        removed
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
        self.lru.clear();
    }

    fn touch(&mut self, key: CompositeTileKey) {
        if let Some(pos) = self.lru.iter().position(|k| *k == key) {
            self.lru.remove(pos);
        }
        self.lru.push_back(key);
    }

    fn enforce_budget(&mut self) {
        while self.tiles.len() > self.max_tiles {
            if let Some(oldest) = self.lru.pop_front() {
                self.tiles.remove(&oldest);
            } else {
                break;
            }
        }
    }

    /// Return the cached `256×256` composited RGBA8 tile for `(doc.id, coord)`, or compute and
    /// cache it incrementally on demand.
    pub fn get_or_composite_tile(
        &mut self,
        doc: &EditorDocument,
        coord: TileCoord,
    ) -> Arc<Vec<u8>> {
        let key = CompositeTileKey {
            doc_id: doc.id,
            coord,
        };
        if let Some(cached) = self.tiles.get(&key).cloned() {
            self.hits += 1;
            self.touch(key);
            return cached;
        }

        self.misses += 1;
        let t0 = Instant::now();
        let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
        let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
        let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
        doc.composite_rect(x0, y0, CPU_TILE_SIZE, CPU_TILE_SIZE, &mut buf);
        self.last_composite_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.tiles_computed += 1;

        let arc = Arc::new(buf);
        self.tiles.insert(key, arc.clone());
        self.touch(key);
        self.enforce_budget();
        arc
    }
}

/// Build the multi-resolution LOD pyramid dimensions (`level 0` = full canvas, halving until the
/// last level fits within [`OVERVIEW_MAX_SIDE_PX`]).
pub fn build_level_dims(canvas_w: u32, canvas_h: u32) -> Vec<[u32; 2]> {
    let mut w = canvas_w.max(1);
    let mut h = canvas_h.max(1);
    let mut dims = vec![[w, h]];
    while w.max(h) > OVERVIEW_MAX_SIDE_PX && dims.len() < 8 {
        w = w.div_ceil(2).max(1);
        h = h.div_ceil(2).max(1);
        dims.push([w, h]);
    }
    dims
}

/// Compute target overview texture dimensions (`<= OVERVIEW_MAX_SIDE_PX` preserving aspect ratio).
pub fn compute_overview_size(canvas_w: u32, canvas_h: u32) -> [u32; 2] {
    let w = canvas_w.max(1);
    let h = canvas_h.max(1);
    let max_dim = w.max(h);
    if max_dim <= OVERVIEW_MAX_SIDE_PX {
        return [w, h];
    }
    let scale = (OVERVIEW_MAX_SIDE_PX as f64) / (max_dim as f64);
    let ow = ((w as f64) * scale).round().max(1.0) as u32;
    let oh = ((h as f64) * scale).round().max(1.0) as u32;
    [ow.min(OVERVIEW_MAX_SIDE_PX), oh.min(OVERVIEW_MAX_SIDE_PX)]
}

/// Compute the union canvas bounding rectangle `[x0, y0, x1, y1]` (clamped to `[0..canvas_w, 0..canvas_h]`)
/// of a set of dirty `256×256` CPU tile coordinates.
pub fn dirty_tiles_canvas_rect(
    coords: &[TileCoord],
    canvas_w: u32,
    canvas_h: u32,
) -> Option<[u32; 4]> {
    if coords.is_empty() || canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for c in coords {
        let tx0 = (i64::from(c.tx) * CPU_TILE_SIZE_I64).clamp(0, i64::from(canvas_w)) as u32;
        let ty0 = (i64::from(c.ty) * CPU_TILE_SIZE_I64).clamp(0, i64::from(canvas_h)) as u32;
        let tx1 = ((i64::from(c.tx) + 1) * CPU_TILE_SIZE_I64).clamp(0, i64::from(canvas_w)) as u32;
        let ty1 = ((i64::from(c.ty) + 1) * CPU_TILE_SIZE_I64).clamp(0, i64::from(canvas_h)) as u32;
        if tx0 < tx1 && ty0 < ty1 {
            min_x = min_x.min(tx0);
            min_y = min_y.min(ty0);
            max_x = max_x.max(tx1);
            max_y = max_y.max(ty1);
        }
    }
    if min_x < max_x && min_y < max_y {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

/// Sample a single composited pixel `(cx, cy)` clamped to `[0..canvas_w-1, 0..canvas_h-1]`
/// using a pre-fetched local map of `256×256` CPU composite tiles.
#[inline]
fn sample_clamped_from_tiles(
    tiles: &HashMap<TileCoord, Arc<Vec<u8>>>,
    cx: i64,
    cy: i64,
    canvas_w: i64,
    canvas_h: i64,
) -> [u8; 4] {
    let x = cx.clamp(0, (canvas_w - 1).max(0));
    let y = cy.clamp(0, (canvas_h - 1).max(0));
    let coord = TileCoord::new(
        x.div_euclid(CPU_TILE_SIZE_I64) as i32,
        y.div_euclid(CPU_TILE_SIZE_I64) as i32,
    );
    let Some(buf) = tiles.get(&coord) else {
        return [0, 0, 0, 0];
    };
    let lx = x.rem_euclid(CPU_TILE_SIZE_I64) as usize;
    let ly = y.rem_euclid(CPU_TILE_SIZE_I64) as usize;
    let idx = (ly * (CPU_TILE_SIZE as usize) + lx) * 4;
    [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
}

/// Build a `512×512` padded GPU tile (`510×510` content + `1 px` clamped guard border) at `lod`
/// directly from `256×256` tiles in [`CpuCompositeCache`] without ever allocating a full-canvas buffer.
pub fn build_padded_gpu_tile_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    level_dims: &[[u32; 2]],
    lod: u8,
    gpu_tx: u32,
    gpu_ty: u32,
) -> Option<PaddedGpuTileData> {
    let lvl_dim = *level_dims.get(usize::from(lod))?;
    let x0_lvl = gpu_tx.checked_mul(GPU_TILE_CONTENT_PX)?;
    let y0_lvl = gpu_ty.checked_mul(GPU_TILE_CONTENT_PX)?;
    if x0_lvl >= lvl_dim[0] || y0_lvl >= lvl_dim[1] {
        return None;
    }

    let content_width = (lvl_dim[0] - x0_lvl).min(GPU_TILE_CONTENT_PX);
    let content_height = (lvl_dim[1] - y0_lvl).min(GPU_TILE_CONTENT_PX);
    let scale = 1i64 << u32::from(lod);
    let canvas_w = i64::from(doc.canvas_width.max(1));
    let canvas_h = i64::from(doc.canvas_height.max(1));

    // Determine all intersecting 256×256 CPU composite tiles (including 1px guard border)
    let src_x0 = ((i64::from(x0_lvl) - 1) * scale).clamp(0, canvas_w - 1);
    let src_y0 = ((i64::from(y0_lvl) - 1) * scale).clamp(0, canvas_h - 1);
    let src_x1 = ((i64::from(x0_lvl + content_width) + 1) * scale - 1).clamp(0, canvas_w - 1);
    let src_y1 = ((i64::from(y0_lvl + content_height) + 1) * scale - 1).clamp(0, canvas_h - 1);

    let cpu_tx0 = src_x0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_ty0 = src_y0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_tx1 = src_x1.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_ty1 = src_y1.div_euclid(CPU_TILE_SIZE_I64) as i32;

    let mut fetched = HashMap::new();
    for ty in cpu_ty0..=cpu_ty1 {
        for tx in cpu_tx0..=cpu_tx1 {
            let coord = TileCoord::new(tx, ty);
            let data = cache.get_or_composite_tile(doc, coord);
            fetched.insert(coord, data);
        }
    }

    let side = GPU_TILE_SIZE_PX as usize;
    let mut rgba8 = vec![0u8; side * side * 4];
    let guard = i64::from(GPU_TILE_GUARD_PX);
    let max_cx_lvl = i64::from(lvl_dim[0] - 1);
    let max_cy_lvl = i64::from(lvl_dim[1] - 1);

    if lod == 0 {
        for py in 0..side {
            let ly = (i64::from(y0_lvl) + py as i64 - guard).clamp(0, max_cy_lvl);
            let row_off = py * side * 4;
            for px in 0..side {
                let lx = (i64::from(x0_lvl) + px as i64 - guard).clamp(0, max_cx_lvl);
                let pixel = sample_clamped_from_tiles(&fetched, lx, ly, canvas_w, canvas_h);
                let dst = row_off + px * 4;
                rgba8[dst..dst + 4].copy_from_slice(&pixel);
            }
        }
    } else {
        // Downsampled LOD: center-sample 2×2 box in premultiplied space for clean edges without halos
        let half = (scale / 2).max(1);
        for py in 0..side {
            let ly = (i64::from(y0_lvl) + py as i64 - guard).clamp(0, max_cy_lvl);
            let cy0 = ly * scale;
            let cy1 = (cy0 + half).min(canvas_h - 1);
            let row_off = py * side * 4;
            for px in 0..side {
                let lx = (i64::from(x0_lvl) + px as i64 - guard).clamp(0, max_cx_lvl);
                let cx0 = lx * scale;
                let cx1 = (cx0 + half).min(canvas_w - 1);

                let s0 = sample_clamped_from_tiles(&fetched, cx0, cy0, canvas_w, canvas_h);
                let s1 = sample_clamped_from_tiles(&fetched, cx1, cy0, canvas_w, canvas_h);
                let s2 = sample_clamped_from_tiles(&fetched, cx0, cy1, canvas_w, canvas_h);
                let s3 = sample_clamped_from_tiles(&fetched, cx1, cy1, canvas_w, canvas_h);

                let pixel = average_4_straight_rgba(s0, s1, s2, s3);
                let dst = row_off + px * 4;
                rgba8[dst..dst + 4].copy_from_slice(&pixel);
            }
        }
    }

    Some(PaddedGpuTileData {
        content_width,
        content_height,
        rgba8,
    })
}

/// Premultiplied-alpha-safe 2×2 box average of 4 Straight RGBA8 samples.
#[inline]
fn average_4_straight_rgba(a: [u8; 4], b: [u8; 4], c: [u8; 4], d: [u8; 4]) -> [u8; 4] {
    let a_sum = u32::from(a[3]) + u32::from(b[3]) + u32::from(c[3]) + u32::from(d[3]);
    if a_sum == 0 {
        return [0, 0, 0, 0];
    }
    let out_a = ((a_sum + 2) / 4) as u8;
    let pr = u32::from(a[0]) * u32::from(a[3])
        + u32::from(b[0]) * u32::from(b[3])
        + u32::from(c[0]) * u32::from(c[3])
        + u32::from(d[0]) * u32::from(d[3]);
    let pg = u32::from(a[1]) * u32::from(a[3])
        + u32::from(b[1]) * u32::from(b[3])
        + u32::from(c[1]) * u32::from(c[3])
        + u32::from(d[1]) * u32::from(d[3]);
    let pb = u32::from(a[2]) * u32::from(a[3])
        + u32::from(b[2]) * u32::from(b[3])
        + u32::from(c[2]) * u32::from(c[3])
        + u32::from(d[2]) * u32::from(d[3]);
    [
        ((pr + a_sum / 2) / a_sum).min(255) as u8,
        ((pg + a_sum / 2) / a_sum).min(255) as u8,
        ((pb + a_sum / 2) / a_sum).min(255) as u8,
        out_a,
    ]
}

/// Composite the full base overview (`<= 1024×1024`) incrementally from cached `256×256` CPU tiles
/// without ever allocating a full-resolution canvas buffer.
pub fn composite_overview_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
) -> Vec<u8> {
    let ow = overview_size[0].max(1);
    let oh = overview_size[1].max(1);
    composite_overview_region_rgba(doc, cache, [ow, oh], [0, 0, ow, oh])
}

/// Composite only the overview sub-rectangle corresponding to a dirty canvas rect `[x0, y0, x1, y1]`,
/// suitable for incremental `TiledViewportPool::update_overview_partial`.
pub fn composite_overview_subrect_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
    dirty_canvas_rect: [u32; 4],
) -> Option<OverviewSubrectData> {
    let ow = overview_size[0].max(1);
    let oh = overview_size[1].max(1);
    let cw = doc.canvas_width.max(1) as f64;
    let ch = doc.canvas_height.max(1) as f64;

    let [cx0, cy0, cx1, cy1] = dirty_canvas_rect;
    if cx0 >= cx1 || cy0 >= cy1 {
        return None;
    }
    let ox0 = (((cx0 as f64) / cw) * (ow as f64)).floor().max(0.0) as u32;
    let oy0 = (((cy0 as f64) / ch) * (oh as f64)).floor().max(0.0) as u32;
    let ox1 = ((((cx1 as f64) / cw) * (ow as f64)).ceil() as u32).clamp(ox0 + 1, ow);
    let oy1 = ((((cy1 as f64) / ch) * (oh as f64)).ceil() as u32).clamp(oy0 + 1, oh);

    let rgba8 = composite_overview_region_rgba(doc, cache, [ow, oh], [ox0, oy0, ox1, oy1]);
    Some(OverviewSubrectData {
        pos: [ox0 as usize, oy0 as usize],
        size: [ox1 - ox0, oy1 - oy0],
        rgba8,
    })
}

fn composite_overview_region_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
    ov_rect: [u32; 4],
) -> Vec<u8> {
    let [ow, oh] = overview_size;
    let [ox0, oy0, ox1, oy1] = ov_rect;
    let rw = (ox1 - ox0) as usize;
    let rh = (oy1 - oy0) as usize;
    let mut out = vec![0u8; rw * rh * 4];
    let cw = doc.canvas_width.max(1) as f64;
    let ch = doc.canvas_height.max(1) as f64;
    let cw_i = i64::from(doc.canvas_width.max(1));
    let ch_i = i64::from(doc.canvas_height.max(1));

    // Cache one active CPU tile at a time along scanlines to avoid repeated HashMap lookups
    let mut last_coord: Option<TileCoord> = None;
    let mut last_buf: Option<Arc<Vec<u8>>> = None;

    for y in oy0..oy1 {
        let cy = ((((y as f64) + 0.5) * ch / (oh as f64)).floor() as i64).clamp(0, ch_i - 1);
        let ty = cy.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ly = cy.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let row_dst = ((y - oy0) as usize) * rw * 4;

        for x in ox0..ox1 {
            let cx = ((((x as f64) + 0.5) * cw / (ow as f64)).floor() as i64).clamp(0, cw_i - 1);
            let tx = cx.div_euclid(CPU_TILE_SIZE_I64) as i32;
            let coord = TileCoord::new(tx, ty);
            if last_coord != Some(coord) {
                last_buf = Some(cache.get_or_composite_tile(doc, coord));
                last_coord = Some(coord);
            }
            if let Some(buf) = &last_buf {
                let lx = cx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
                let src = (ly * (CPU_TILE_SIZE as usize) + lx) * 4;
                let dst = row_dst + ((x - ox0) as usize) * 4;
                out[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
            }
        }
    }
    out
}
