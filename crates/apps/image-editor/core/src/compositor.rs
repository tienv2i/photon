//! Incremental CPU Tile Compositor, bounded LRU `256×256` Composite Tile Cache,
//! LOD pyramid math, Mipmap-accelerated LOD-native compositing, 3-Tier Layer Stack Projection
//! Cache (`Below` + `Active` + `Above`), and `512×512` padded GPU tile bridge
//! (`510×510` content + `1 px` guard border).
//!
//! Pure Rust (zero GUI / `egui` / OpenGL dependencies) so it can run deterministically on a
//! background compositor thread or in headless unit/benchmark tests.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;

use editor_protocol::{BlendMode, DocumentId};
use rayon::prelude::*;

use crate::blend::blend_normal_straight_fast;
use crate::document::{DocumentRenderSnapshot, EditorDocument, Layer, LayerContent};
use crate::pyramid::{TileMipCache, composite_layers_range_lod_onto, composite_rect_layers_lod};
use crate::tile::{CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord};

/// GPU tile geometry mirrored from `comp-egui-viewport` (`512×512` = `510×510` + `1 px` guard).
pub const GPU_TILE_SIZE_PX: u32 = 512;
pub const GPU_TILE_GUARD_PX: u32 = 1;
pub const GPU_TILE_CONTENT_PX: u32 = GPU_TILE_SIZE_PX - 2 * GPU_TILE_GUARD_PX;

/// Maximum side length for the base overview texture (`<= 1024 px`).
pub const OVERVIEW_MAX_SIDE_PX: u32 = 1024;

/// Cooperative cancellation token checked before each `256×256` CPU tile composite.
#[derive(Debug, Clone, Copy)]
pub struct CancelToken<'a> {
    pub latest_epoch: &'a AtomicU64,
    pub expected_epoch: u64,
}

impl<'a> CancelToken<'a> {
    #[inline]
    pub const fn new(latest_epoch: &'a AtomicU64, expected_epoch: u64) -> Self {
        Self {
            latest_epoch,
            expected_epoch,
        }
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.latest_epoch.load(Ordering::Relaxed) != self.expected_epoch
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompositeTileKey {
    pub doc_id: DocumentId,
    pub lod: u8,
    pub coord: TileCoord,
}

impl CompositeTileKey {
    #[inline]
    pub const fn new(doc_id: DocumentId, lod: u8, coord: TileCoord) -> Self {
        Self { doc_id, lod, coord }
    }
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
    pub mip_tiles_cached: usize,
    pub mip_tiles_built: u64,
    pub projection_hits: u64,
}

struct CachedCpuTile {
    data: Arc<Vec<u8>>,
    last_used_tick: u64,
}

/// 3-Tier Layer Stack Partition (`Below` + `Active Clip-Group` + `Above`) for fast interactive
/// edits on documents with many layers (`>= 3` layers).
#[derive(Debug, Clone)]
struct ProjectionPartition {
    below_range: Range<usize>,
    active_range: Range<usize>,
    above_range: Range<usize>,
    below_fingerprint: u64,
    /// `Some(fp)` only when `above_range.len() >= 2` and every layer in `above_range` uses
    /// `BlendMode::Normal` (associative), guaranteeing 100% pixel parity with full-stack compositing.
    above_normal_fingerprint: Option<u64>,
}

fn hash_layer_range(layers: &[Layer], range: Range<usize>, canvas_bg: Option<[u8; 3]>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    canvas_bg.hash(&mut h);
    range.start.hash(&mut h);
    range.end.hash(&mut h);
    for layer in &layers[range] {
        layer.meta.id.0.hash(&mut h);
        layer.meta.visible.hash(&mut h);
        layer.meta.effective_opacity().to_bits().hash(&mut h);
        layer.meta.blend_if_ranges().hash(&mut h);
        layer.meta.parent_id.hash(&mut h);
        (layer.meta.blend_mode as u8).hash(&mut h);
        layer.meta.offset_x.hash(&mut h);
        layer.meta.offset_y.hash(&mut h);
        layer.meta.clipped_to_below.hash(&mut h);
        layer.meta.mask_enabled.hash(&mut h);
        layer.meta.mask_offset_x.hash(&mut h);
        layer.meta.mask_offset_y.hash(&mut h);
        match &layer.content {
            LayerContent::Raster(s) => {
                1u8.hash(&mut h);
                s.content_revision().hash(&mut h);
                s.tile_count().hash(&mut h);
            }
            LayerContent::Vector(v) => {
                2u8.hash(&mut h);
                v.revision.hash(&mut h);
                v.cached_surface.content_revision().hash(&mut h);
                v.cached_surface.tile_count().hash(&mut h);
            }
            LayerContent::Text(t) => {
                3u8.hash(&mut h);
                t.revision.hash(&mut h);
                t.cached_surface.content_revision().hash(&mut h);
                t.cached_surface.tile_count().hash(&mut h);
            }
            LayerContent::Adjustment(spec) => {
                4u8.hash(&mut h);
                if let Ok(bytes) = serde_json::to_vec(spec) {
                    bytes.hash(&mut h);
                }
            }
            _ => 0u8.hash(&mut h),
        }
        match &layer.mask {
            Some(m) => {
                1u8.hash(&mut h);
                m.default_value().hash(&mut h);
                m.content_revision().hash(&mut h);
                m.tile_count().hash(&mut h);
            }
            None => 0u8.hash(&mut h),
        }
    }
    h.finish()
}

fn compute_projection_partition(snap: &DocumentRenderSnapshot) -> Option<ProjectionPartition> {
    if snap.layers.len() < 3 {
        return None;
    }
    let active_id = snap.active_layer_id?;
    let active_idx = snap.layers.iter().position(|l| l.meta.id == active_id)?;

    // Expand active_idx to its full clipping group `[group_start..group_end]`
    let mut group_start = active_idx;
    while group_start > 0 && snap.layers[group_start].meta.clipped_to_below {
        group_start -= 1;
    }
    let mut group_end = active_idx + 1;
    while group_end < snap.layers.len() && snap.layers[group_end].meta.clipped_to_below {
        group_end += 1;
    }

    let below_range = 0..group_start;
    let active_range = group_start..group_end;
    let above_range = group_end..snap.layers.len();

    if below_range.is_empty() && above_range.len() < 2 {
        return None;
    }

    let below_fingerprint = hash_layer_range(&snap.layers, below_range.clone(), snap.background);
    let above_all_normal = above_range.len() >= 2
        && snap.layers[above_range.clone()].iter().all(|l| {
            l.meta.blend_mode == BlendMode::Normal
                && !matches!(l.content, LayerContent::Adjustment(_))
        });
    let above_normal_fingerprint = if above_all_normal {
        Some(hash_layer_range(&snap.layers, above_range.clone(), None))
    } else {
        None
    };

    Some(ProjectionPartition {
        below_range,
        active_range,
        above_range,
        below_fingerprint,
        above_normal_fingerprint,
    })
}

/// Blends an opaque/semi-transparent pre-composited Normal `src` tile onto `dst` tile.
fn blend_normal_tile_over(dst: &mut [u8], src: &[u8]) {
    const INV_255: f32 = 1.0 / 255.0;
    let dst_chunks = dst.as_chunks_mut::<4>().0;
    let src_chunks = src.as_chunks::<4>().0;
    for (d, &s) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
        let sa_u8 = s[3];
        if sa_u8 == 0 {
            continue;
        }
        if sa_u8 == 255 || d[3] == 0 {
            *d = s;
            continue;
        }
        blend_normal_straight_fast(d, s, f32::from(sa_u8) * INV_255);
    }
}

/// Bounded O(1)-amortized LRU cache of composited `256×256` RGBA8 canvas tiles, plus lazy
/// incremental Mipmap Tile Pyramid (`TileMipCache`) and 3-Tier Layer Stack Projection Cache.
///
/// Keyed by `(DocumentId, lod, TileCoord)` and invalidated selectively from `EditorDocument::dirty_tiles`,
/// so untouched tiles remain valid across edits, and metadata-only ops (`RenameLayer`, etc.) or
/// pan/zoom perform **0 recomposites**.
pub struct CpuCompositeCache {
    tiles: HashMap<CompositeTileKey, CachedCpuTile>,
    lru_queue: VecDeque<(CompositeTileKey, u64)>,
    tick: u64,
    max_tiles: usize,
    max_bytes: u64,
    hits: u64,
    misses: u64,
    tiles_computed: u64,
    last_composite_ms: f64,
    mip_cache: TileMipCache,
    // 3-Tier Projection Cache (Below + Above)
    below_fp: u64,
    below_doc: Option<DocumentId>,
    below_tiles: HashMap<(u8, TileCoord), Arc<Vec<u8>>>,
    above_fp: u64,
    above_doc: Option<DocumentId>,
    above_tiles: HashMap<(u8, TileCoord), Arc<Vec<u8>>>,
    projection_hits: u64,
}

impl CpuCompositeCache {
    pub fn new(max_bytes: u64) -> Self {
        let tile_bytes = CPU_TILE_RGBA_BYTES as u64;
        let max_tiles = ((max_bytes / tile_bytes) as usize).max(16);
        Self {
            tiles: HashMap::new(),
            lru_queue: VecDeque::new(),
            tick: 0,
            max_tiles,
            max_bytes: (max_tiles as u64) * tile_bytes,
            hits: 0,
            misses: 0,
            tiles_computed: 0,
            last_composite_ms: 0.0,
            mip_cache: TileMipCache::new(max_bytes),
            below_fp: 0,
            below_doc: None,
            below_tiles: HashMap::new(),
            above_fp: 0,
            above_doc: None,
            above_tiles: HashMap::new(),
            projection_hits: 0,
        }
    }

    pub fn set_budget_bytes(&mut self, max_bytes: u64) {
        let tile_bytes = CPU_TILE_RGBA_BYTES as u64;
        self.max_tiles = ((max_bytes / tile_bytes) as usize).max(16);
        self.max_bytes = (self.max_tiles as u64) * tile_bytes;
        self.mip_cache.set_budget_bytes(max_bytes);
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
            mip_tiles_cached: self.mip_cache.cached_rgba_tiles(),
            mip_tiles_built: self.mip_cache.mip_tiles_built,
            projection_hits: self.projection_hits,
        }
    }

    pub fn cached_tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn cached_bytes(&self) -> u64 {
        (self.tiles.len() as u64) * (CPU_TILE_RGBA_BYTES as u64)
    }

    pub fn contains(&self, doc_id: DocumentId, coord: TileCoord) -> bool {
        self.contains_lod(doc_id, 0, coord)
    }

    pub fn contains_lod(&self, doc_id: DocumentId, lod: u8, coord: TileCoord) -> bool {
        self.tiles
            .contains_key(&CompositeTileKey::new(doc_id, lod, coord))
    }

    /// Invalidate only the specified `256×256` LOD-0 tiles of `doc_id` AND their corresponding
    /// parent tiles at all higher LOD levels (`lod > 0`).
    pub fn invalidate_tiles(&mut self, doc_id: DocumentId, coords: &[TileCoord]) -> usize {
        let mut removed = 0usize;
        for &coord in coords {
            if self
                .tiles
                .remove(&CompositeTileKey::new(doc_id, 0, coord))
                .is_some()
            {
                removed += 1;
            }
            for lod in 1u8..=7 {
                let pcoord = TileCoord::new(coord.tx >> lod, coord.ty >> lod);
                if self
                    .tiles
                    .remove(&CompositeTileKey::new(doc_id, lod, pcoord))
                    .is_some()
                {
                    removed += 1;
                }
            }
        }
        self.maybe_compact_lru();
        removed
    }

    /// Remove all cached composite tiles belonging to `doc_id` (e.g. on resize or close).
    pub fn evict_document(&mut self, doc_id: DocumentId) -> usize {
        let before = self.tiles.len();
        self.tiles.retain(|k, _| k.doc_id != doc_id);
        let removed = before.saturating_sub(self.tiles.len());
        if removed > 0 {
            self.lru_queue.retain(|(k, _)| k.doc_id != doc_id);
        }
        if self.below_doc == Some(doc_id) {
            self.below_tiles.clear();
            self.below_doc = None;
            self.below_fp = 0;
        }
        if self.above_doc == Some(doc_id) {
            self.above_tiles.clear();
            self.above_doc = None;
            self.above_fp = 0;
        }
        removed
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
        self.lru_queue.clear();
        self.mip_cache.clear();
        self.below_tiles.clear();
        self.below_doc = None;
        self.below_fp = 0;
        self.above_tiles.clear();
        self.above_doc = None;
        self.above_fp = 0;
    }

    /// Lookup a cached tile without computing it, updating LRU tick on hit.
    pub fn get_cached(&mut self, key: CompositeTileKey) -> Option<Arc<Vec<u8>>> {
        if let Some(entry) = self.tiles.get_mut(&key) {
            self.hits += 1;
            self.tick = self.tick.wrapping_add(1);
            entry.last_used_tick = self.tick;
            self.lru_queue.push_back((key, self.tick));
            let data = entry.data.clone();
            self.maybe_compact_lru();
            Some(data)
        } else {
            None
        }
    }

    /// Insert an externally-computed tile (e.g. from parallel batch compositing) into the cache.
    pub fn insert_computed(
        &mut self,
        key: CompositeTileKey,
        buf: Vec<u8>,
        elapsed_ms: f64,
    ) -> Arc<Vec<u8>> {
        self.misses += 1;
        self.tiles_computed += 1;
        self.last_composite_ms = elapsed_ms;
        let arc = Arc::new(buf);
        self.tick = self.tick.wrapping_add(1);
        self.tiles.insert(
            key,
            CachedCpuTile {
                data: arc.clone(),
                last_used_tick: self.tick,
            },
        );
        self.lru_queue.push_back((key, self.tick));
        self.enforce_budget();
        self.maybe_compact_lru();
        arc
    }

    fn enforce_budget(&mut self) {
        while self.tiles.len() > self.max_tiles {
            if let Some((oldest_key, ts)) = self.lru_queue.pop_front() {
                if self
                    .tiles
                    .get(&oldest_key)
                    .is_some_and(|e| e.last_used_tick == ts)
                {
                    self.tiles.remove(&oldest_key);
                }
            } else {
                break;
            }
        }
    }

    fn maybe_compact_lru(&mut self) {
        let cap = (self.max_tiles * 4).max(256);
        if self.lru_queue.len() > cap {
            let tiles = &self.tiles;
            self.lru_queue
                .retain(|(k, ts)| tiles.get(k).is_some_and(|e| e.last_used_tick == *ts));
        }
    }

    /// Return the cached `256×256` composited RGBA8 tile for `(doc.id, 0, coord)`, or compute and
    /// cache it incrementally on demand.
    pub fn get_or_composite_tile(
        &mut self,
        doc: &EditorDocument,
        coord: TileCoord,
    ) -> Arc<Vec<u8>> {
        let key = CompositeTileKey::new(doc.id, 0, coord);
        if let Some(cached) = self.get_cached(key) {
            return cached;
        }
        let t0 = Instant::now();
        let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
        let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
        let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
        doc.composite_rect(x0, y0, CPU_TILE_SIZE, CPU_TILE_SIZE, &mut buf);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.insert_computed(key, buf, elapsed_ms)
    }

    /// Return the cached `256×256` composited RGBA8 tile for `(snap.id, lod, coord)`, using
    /// mipmap pyramid + 3-tier projection cache when applicable.
    pub fn get_or_composite_tile_snapshot_lod(
        &mut self,
        snap: &DocumentRenderSnapshot,
        lod: u8,
        coord: TileCoord,
    ) -> Arc<Vec<u8>> {
        let batch = self.get_or_composite_tiles_lod_batch(snap, lod, &[coord], None);
        batch
            .and_then(|mut v| v.pop())
            .unwrap_or_else(|| Arc::new(vec![0u8; CPU_TILE_RGBA_BYTES]))
    }

    /// Batch-fetch or composite a list of `256×256` tiles at `lod` in parallel using `rayon`,
    /// backed by lazy incremental mipmaps (`TileMipCache`) and 3-Tier Layer Stack Projection Cache.
    /// Returns `None` if `cancel` triggers before completion.
    pub fn get_or_composite_tiles_lod_batch(
        &mut self,
        snap: &DocumentRenderSnapshot,
        lod: u8,
        coords: &[TileCoord],
        cancel: Option<CancelToken<'_>>,
    ) -> Option<Vec<Arc<Vec<u8>>>> {
        if coords.is_empty() {
            return Some(Vec::new());
        }

        let mut results: Vec<Option<Arc<Vec<u8>>>> = Vec::with_capacity(coords.len());
        let mut missing_indices: Vec<(usize, TileCoord)> = Vec::new();

        for (i, &coord) in coords.iter().enumerate() {
            let key = CompositeTileKey::new(snap.id, lod, coord);
            if let Some(cached) = self.get_cached(key) {
                results.push(Some(cached));
            } else {
                results.push(None);
                missing_indices.push((i, coord));
            }
        }

        if missing_indices.is_empty() {
            return Some(results.into_iter().map(|o| o.unwrap()).collect());
        }
        if cancel.is_some_and(|c| c.is_cancelled()) {
            return None;
        }

        let t0 = Instant::now();

        // 1. Lazily prepare missing mipmap tiles for the bounding box of missing coords (in parallel)
        if lod > 0 {
            let mut min_tx = i32::MAX;
            let mut min_ty = i32::MAX;
            let mut max_tx = i32::MIN;
            let mut max_ty = i32::MIN;
            for &(_, c) in &missing_indices {
                min_tx = min_tx.min(c.tx);
                min_ty = min_ty.min(c.ty);
                max_tx = max_tx.max(c.tx);
                max_ty = max_ty.max(c.ty);
            }
            let x0_lod = i64::from(min_tx) * CPU_TILE_SIZE_I64;
            let y0_lod = i64::from(min_ty) * CPU_TILE_SIZE_I64;
            let x1_lod = (i64::from(max_tx) + 1) * CPU_TILE_SIZE_I64;
            let y1_lod = (i64::from(max_ty) + 1) * CPU_TILE_SIZE_I64;
            self.mip_cache.prepare_layers_for_rect(
                &snap.layers,
                lod,
                x0_lod,
                y0_lod,
                x1_lod,
                y1_lod,
            );
        }

        if cancel.is_some_and(|c| c.is_cancelled()) {
            return None;
        }

        // 2. 3-Tier Layer Stack Projection Cache (`Below` + `Active` + `Above`)
        let partition = compute_projection_partition(snap);
        if let Some(ref part) = partition {
            let proj_cap = (self.max_tiles / 2).max(16);
            // Prepare `below` cache
            if !part.below_range.is_empty() {
                if self.below_doc != Some(snap.id) || self.below_fp != part.below_fingerprint {
                    self.below_tiles.clear();
                    self.below_doc = Some(snap.id);
                    self.below_fp = part.below_fingerprint;
                }
                let missing_below: Vec<TileCoord> = missing_indices
                    .iter()
                    .map(|&(_, c)| c)
                    .filter(|c| !self.below_tiles.contains_key(&(lod, *c)))
                    .collect();
                if !missing_below.is_empty() {
                    let mip_ref = &self.mip_cache;
                    let built: Vec<(TileCoord, Vec<u8>)> = if missing_below.len() >= 2 {
                        missing_below
                            .into_par_iter()
                            .filter_map(|coord| {
                                if cancel.is_some_and(|c| c.is_cancelled()) {
                                    return None;
                                }
                                let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
                                init_bg(&mut buf, snap.background);
                                let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
                                let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
                                composite_layers_range_lod_onto(
                                    &snap.layers,
                                    part.below_range.clone(),
                                    lod,
                                    x0,
                                    y0,
                                    CPU_TILE_SIZE,
                                    CPU_TILE_SIZE,
                                    mip_ref,
                                    &mut buf,
                                );
                                Some((coord, buf))
                            })
                            .collect()
                    } else {
                        missing_below
                            .into_iter()
                            .map(|coord| {
                                let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
                                init_bg(&mut buf, snap.background);
                                let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
                                let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
                                composite_layers_range_lod_onto(
                                    &snap.layers,
                                    part.below_range.clone(),
                                    lod,
                                    x0,
                                    y0,
                                    CPU_TILE_SIZE,
                                    CPU_TILE_SIZE,
                                    mip_ref,
                                    &mut buf,
                                );
                                (coord, buf)
                            })
                            .collect()
                    };
                    if cancel.is_some_and(|c| c.is_cancelled()) {
                        return None;
                    }
                    if self.below_tiles.len() + built.len() > proj_cap {
                        self.below_tiles.clear();
                    }
                    for (c, buf) in built {
                        self.below_tiles.insert((lod, c), Arc::new(buf));
                    }
                } else {
                    self.projection_hits += missing_indices.len() as u64;
                }
            }

            // Prepare `above` cache (only when all above layers use Normal blend mode)
            if let Some(above_fp) = part.above_normal_fingerprint {
                if self.above_doc != Some(snap.id) || self.above_fp != above_fp {
                    self.above_tiles.clear();
                    self.above_doc = Some(snap.id);
                    self.above_fp = above_fp;
                }
                let missing_above: Vec<TileCoord> = missing_indices
                    .iter()
                    .map(|&(_, c)| c)
                    .filter(|c| !self.above_tiles.contains_key(&(lod, *c)))
                    .collect();
                if !missing_above.is_empty() {
                    let mip_ref = &self.mip_cache;
                    let built: Vec<(TileCoord, Vec<u8>)> = if missing_above.len() >= 2 {
                        missing_above
                            .into_par_iter()
                            .filter_map(|coord| {
                                if cancel.is_some_and(|c| c.is_cancelled()) {
                                    return None;
                                }
                                let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
                                let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
                                let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
                                composite_layers_range_lod_onto(
                                    &snap.layers,
                                    part.above_range.clone(),
                                    lod,
                                    x0,
                                    y0,
                                    CPU_TILE_SIZE,
                                    CPU_TILE_SIZE,
                                    mip_ref,
                                    &mut buf,
                                );
                                Some((coord, buf))
                            })
                            .collect()
                    } else {
                        missing_above
                            .into_iter()
                            .map(|coord| {
                                let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];
                                let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
                                let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
                                composite_layers_range_lod_onto(
                                    &snap.layers,
                                    part.above_range.clone(),
                                    lod,
                                    x0,
                                    y0,
                                    CPU_TILE_SIZE,
                                    CPU_TILE_SIZE,
                                    mip_ref,
                                    &mut buf,
                                );
                                (coord, buf)
                            })
                            .collect()
                    };
                    if cancel.is_some_and(|c| c.is_cancelled()) {
                        return None;
                    }
                    if self.above_tiles.len() + built.len() > proj_cap {
                        self.above_tiles.clear();
                    }
                    for (c, buf) in built {
                        self.above_tiles.insert((lod, c), Arc::new(buf));
                    }
                } else {
                    self.projection_hits += missing_indices.len() as u64;
                }
            }
        }

        // 3. Composite all missing tiles in parallel via `rayon`
        let mip_ref = &self.mip_cache;
        let below_ref = &self.below_tiles;
        let above_ref = &self.above_tiles;
        let part_ref = partition.as_ref();

        let compute_one =
            |(idx, coord): (usize, TileCoord)| -> Option<(usize, TileCoord, Vec<u8>)> {
                if cancel.is_some_and(|c| c.is_cancelled()) {
                    return None;
                }
                let x0 = coord.tx.saturating_mul(CPU_TILE_SIZE as i32);
                let y0 = coord.ty.saturating_mul(CPU_TILE_SIZE as i32);
                let mut buf = vec![0u8; CPU_TILE_RGBA_BYTES];

                if let Some(part) = part_ref {
                    // Start from cached `below` or background
                    if !part.below_range.is_empty()
                        && let Some(below_arc) = below_ref.get(&(lod, coord))
                    {
                        buf.copy_from_slice(below_arc.as_slice());
                    } else {
                        init_bg(&mut buf, snap.background);
                        if !part.below_range.is_empty() {
                            composite_layers_range_lod_onto(
                                &snap.layers,
                                part.below_range.clone(),
                                lod,
                                x0,
                                y0,
                                CPU_TILE_SIZE,
                                CPU_TILE_SIZE,
                                mip_ref,
                                &mut buf,
                            );
                        }
                    }
                    // Composite `active` clip-group
                    composite_layers_range_lod_onto(
                        &snap.layers,
                        part.active_range.clone(),
                        lod,
                        x0,
                        y0,
                        CPU_TILE_SIZE,
                        CPU_TILE_SIZE,
                        mip_ref,
                        &mut buf,
                    );
                    // Composite `above` (cached Normal tile if available, otherwise direct range)
                    if !part.above_range.is_empty() {
                        if part.above_normal_fingerprint.is_some()
                            && let Some(above_arc) = above_ref.get(&(lod, coord))
                        {
                            blend_normal_tile_over(&mut buf, above_arc.as_slice());
                        } else {
                            composite_layers_range_lod_onto(
                                &snap.layers,
                                part.above_range.clone(),
                                lod,
                                x0,
                                y0,
                                CPU_TILE_SIZE,
                                CPU_TILE_SIZE,
                                mip_ref,
                                &mut buf,
                            );
                        }
                    }
                } else {
                    composite_rect_layers_lod(
                        &snap.layers,
                        snap.background,
                        lod,
                        x0,
                        y0,
                        CPU_TILE_SIZE,
                        CPU_TILE_SIZE,
                        mip_ref,
                        &mut buf,
                    );
                }
                Some((idx, coord, buf))
            };

        let computed: Vec<(usize, TileCoord, Vec<u8>)> = if missing_indices.len() >= 2 {
            missing_indices
                .into_par_iter()
                .filter_map(compute_one)
                .collect()
        } else {
            missing_indices
                .into_iter()
                .filter_map(compute_one)
                .collect()
        };

        if cancel.is_some_and(|c| c.is_cancelled()) {
            return None;
        }

        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let per_tile_ms = elapsed_ms / (computed.len().max(1) as f64);
        for (idx, coord, buf) in computed {
            let key = CompositeTileKey::new(snap.id, lod, coord);
            let arc = self.insert_computed(key, buf, per_tile_ms);
            results[idx] = Some(arc);
        }

        Some(results.into_iter().map(|o| o.unwrap()).collect())
    }
}

#[inline]
fn init_bg(buf: &mut [u8], canvas_bg: Option<[u8; 3]>) {
    if let Some([r, g, b]) = canvas_bg {
        for px in buf.as_chunks_mut::<4>().0 {
            *px = [r, g, b, 255];
        }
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

/// Dense 2D grid of pre-fetched `256×256` CPU tiles covering `[tx0..=tx1, ty0..=ty1]` for O(1)
/// array-indexed access without `HashMap` lookups in hot assembly loops.
struct TileGrid {
    tx0: i32,
    ty0: i32,
    cols: usize,
    tiles: Vec<Arc<Vec<u8>>>,
}

impl TileGrid {
    #[inline(always)]
    fn get(&self, tx: i32, ty: i32) -> &[u8] {
        let idx = ((ty - self.ty0) as usize) * self.cols + ((tx - self.tx0) as usize);
        self.tiles[idx].as_slice()
    }
}

/// Assemble a `512×512` padded GPU tile (`510×510` content + `1 px` guard border) by copying
/// contiguous scanline runs directly from a 1:1 `TileGrid` at `lod` (at most 3 `copy_from_slice`
/// calls per row, for ANY `lod >= 0`).
fn assemble_padded_gpu_tile_1to1(
    grid: &TileGrid,
    x0_lvl: u32,
    y0_lvl: u32,
    lvl_dim: [u32; 2],
) -> Vec<u8> {
    let side = GPU_TILE_SIZE_PX as usize;
    let mut rgba8 = vec![0u8; side * side * 4];
    let guard = i64::from(GPU_TILE_GUARD_PX);
    let max_x = i64::from(lvl_dim[0] - 1);
    let max_y = i64::from(lvl_dim[1] - 1);
    let cpu_side = CPU_TILE_SIZE as usize;

    for py in 0..side {
        let ly = (i64::from(y0_lvl) + py as i64 - guard).clamp(0, max_y);
        let ty = ly.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let tile_ly = ly.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let row_dst = py * side * 4;

        let mut px = 0usize;
        while px < side {
            let raw_lx = i64::from(x0_lvl) + px as i64 - guard;
            let lx = raw_lx.clamp(0, max_x);
            let tx = lx.div_euclid(CPU_TILE_SIZE_I64) as i32;
            let tile_lx = lx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
            let buf = grid.get(tx, ty);

            if raw_lx < 0 {
                let src_off = (tile_ly * cpu_side + tile_lx) * 4;
                let dst_off = row_dst + px * 4;
                rgba8[dst_off..dst_off + 4].copy_from_slice(&buf[src_off..src_off + 4]);
                px += 1;
            } else if raw_lx >= max_x {
                let src_off = (tile_ly * cpu_side + tile_lx) * 4;
                let last_px = [
                    buf[src_off],
                    buf[src_off + 1],
                    buf[src_off + 2],
                    buf[src_off + 3],
                ];
                for dst in rgba8[row_dst + px * 4..row_dst + side * 4]
                    .as_chunks_mut::<4>()
                    .0
                {
                    *dst = last_px;
                }
                break;
            } else {
                let avail_in_tile = cpu_side - tile_lx;
                let avail_in_level = (max_x - raw_lx + 1) as usize;
                let avail_in_gpu = side - px;
                let run = avail_in_tile.min(avail_in_level).min(avail_in_gpu);
                let src_off = (tile_ly * cpu_side + tile_lx) * 4;
                let dst_off = row_dst + px * 4;
                let bytes = run * 4;
                rgba8[dst_off..dst_off + bytes].copy_from_slice(&buf[src_off..src_off + bytes]);
                px += run;
            }
        }
    }

    rgba8
}

/// Build a `512×512` padded GPU tile (`510×510` content + `1 px` clamped guard border) at `lod`
/// directly from LOD-native `256×256` tiles in [`CpuCompositeCache`] without ever allocating a
/// full-canvas buffer.
pub fn build_padded_gpu_tile_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    level_dims: &[[u32; 2]],
    lod: u8,
    gpu_tx: u32,
    gpu_ty: u32,
) -> Option<PaddedGpuTileData> {
    let snap = doc.render_snapshot();
    build_padded_gpu_tile_rgba_snapshot(&snap, cache, level_dims, lod, gpu_tx, gpu_ty, None)
}

/// Lock-free LOD-native snapshot version of [`build_padded_gpu_tile_rgba`] with cooperative
/// cancellation and `rayon` parallel tile compositing.
pub fn build_padded_gpu_tile_rgba_snapshot(
    snap: &DocumentRenderSnapshot,
    cache: &mut CpuCompositeCache,
    level_dims: &[[u32; 2]],
    lod: u8,
    gpu_tx: u32,
    gpu_ty: u32,
    cancel: Option<CancelToken<'_>>,
) -> Option<PaddedGpuTileData> {
    let lvl_dim = *level_dims.get(usize::from(lod))?;
    let x0_lvl = gpu_tx.checked_mul(GPU_TILE_CONTENT_PX)?;
    let y0_lvl = gpu_ty.checked_mul(GPU_TILE_CONTENT_PX)?;
    if x0_lvl >= lvl_dim[0] || y0_lvl >= lvl_dim[1] {
        return None;
    }

    let content_width = (lvl_dim[0] - x0_lvl).min(GPU_TILE_CONTENT_PX);
    let content_height = (lvl_dim[1] - y0_lvl).min(GPU_TILE_CONTENT_PX);
    let lvl_w = i64::from(lvl_dim[0].max(1));
    let lvl_h = i64::from(lvl_dim[1].max(1));

    // Determine the <= 9 intersecting 256×256 CPU composite tiles AT `lod` (including 1px guard)
    let src_x0 = (i64::from(x0_lvl) - 1).clamp(0, lvl_w - 1);
    let src_y0 = (i64::from(y0_lvl) - 1).clamp(0, lvl_h - 1);
    let src_x1 = (i64::from(x0_lvl + content_width)).clamp(0, lvl_w - 1);
    let src_y1 = (i64::from(y0_lvl + content_height)).clamp(0, lvl_h - 1);

    let cpu_tx0 = src_x0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_ty0 = src_y0.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_tx1 = src_x1.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_ty1 = src_y1.div_euclid(CPU_TILE_SIZE_I64) as i32;

    let cols = (cpu_tx1 - cpu_tx0 + 1) as usize;
    let rows = (cpu_ty1 - cpu_ty0 + 1) as usize;
    let mut coords = Vec::with_capacity(cols * rows);
    for ty in cpu_ty0..=cpu_ty1 {
        for tx in cpu_tx0..=cpu_tx1 {
            coords.push(TileCoord::new(tx, ty));
        }
    }

    let tiles = cache.get_or_composite_tiles_lod_batch(snap, lod, &coords, cancel)?;
    let grid = TileGrid {
        tx0: cpu_tx0,
        ty0: cpu_ty0,
        cols,
        tiles,
    };

    let rgba8 = assemble_padded_gpu_tile_1to1(&grid, x0_lvl, y0_lvl, lvl_dim);
    Some(PaddedGpuTileData {
        content_width,
        content_height,
        rgba8,
    })
}

/// Atomically build a batch of `512×512` padded GPU tiles at `lod` from a single
/// [`DocumentRenderSnapshot`].
///
/// Deduplicates all intersecting `256×256` CPU composite tiles across the entire batch, composites
/// missing CPU tiles in one `rayon` parallel sweep, and assembles all GPU tiles in parallel so the
/// UI thread can swap every visible tile in the same frame with **0 tile tearing**.
pub fn build_padded_gpu_tiles_batch_snapshot(
    snap: &DocumentRenderSnapshot,
    cache: &mut CpuCompositeCache,
    level_dims: &[[u32; 2]],
    lod: u8,
    gpu_coords: &[(u32, u32)],
    cancel: Option<CancelToken<'_>>,
) -> Option<Vec<((u32, u32), PaddedGpuTileData)>> {
    if gpu_coords.is_empty() {
        return Some(Vec::new());
    }
    let lvl_dim = *level_dims.get(usize::from(lod))?;
    let lvl_w = i64::from(lvl_dim[0].max(1));
    let lvl_h = i64::from(lvl_dim[1].max(1));

    struct TileSpec {
        gpu_tx: u32,
        gpu_ty: u32,
        x0_lvl: u32,
        y0_lvl: u32,
        content_width: u32,
        content_height: u32,
        cpu_tx0: i32,
        cpu_ty0: i32,
        cpu_tx1: i32,
        cpu_ty1: i32,
    }

    let mut specs = Vec::with_capacity(gpu_coords.len());
    let mut cpu_coord_index: HashMap<TileCoord, usize> = HashMap::new();
    let mut unique_cpu_coords: Vec<TileCoord> = Vec::new();

    for &(gpu_tx, gpu_ty) in gpu_coords {
        let Some(x0_lvl) = gpu_tx.checked_mul(GPU_TILE_CONTENT_PX) else {
            continue;
        };
        let Some(y0_lvl) = gpu_ty.checked_mul(GPU_TILE_CONTENT_PX) else {
            continue;
        };
        if x0_lvl >= lvl_dim[0] || y0_lvl >= lvl_dim[1] {
            continue;
        }
        let content_width = (lvl_dim[0] - x0_lvl).min(GPU_TILE_CONTENT_PX);
        let content_height = (lvl_dim[1] - y0_lvl).min(GPU_TILE_CONTENT_PX);

        let src_x0 = (i64::from(x0_lvl) - 1).clamp(0, lvl_w - 1);
        let src_y0 = (i64::from(y0_lvl) - 1).clamp(0, lvl_h - 1);
        let src_x1 = (i64::from(x0_lvl + content_width)).clamp(0, lvl_w - 1);
        let src_y1 = (i64::from(y0_lvl + content_height)).clamp(0, lvl_h - 1);

        let cpu_tx0 = src_x0.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let cpu_ty0 = src_y0.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let cpu_tx1 = src_x1.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let cpu_ty1 = src_y1.div_euclid(CPU_TILE_SIZE_I64) as i32;

        for ty in cpu_ty0..=cpu_ty1 {
            for tx in cpu_tx0..=cpu_tx1 {
                let c = TileCoord::new(tx, ty);
                cpu_coord_index.entry(c).or_insert_with(|| {
                    let idx = unique_cpu_coords.len();
                    unique_cpu_coords.push(c);
                    idx
                });
            }
        }

        specs.push(TileSpec {
            gpu_tx,
            gpu_ty,
            x0_lvl,
            y0_lvl,
            content_width,
            content_height,
            cpu_tx0,
            cpu_ty0,
            cpu_tx1,
            cpu_ty1,
        });
    }

    if specs.is_empty() {
        return Some(Vec::new());
    }

    let cpu_tiles =
        cache.get_or_composite_tiles_lod_batch(snap, lod, &unique_cpu_coords, cancel)?;
    if cancel.is_some_and(|c| c.is_cancelled()) {
        return None;
    }

    let assemble_one = |s: &TileSpec| -> ((u32, u32), PaddedGpuTileData) {
        let cols = (s.cpu_tx1 - s.cpu_tx0 + 1) as usize;
        let rows = (s.cpu_ty1 - s.cpu_ty0 + 1) as usize;
        let mut local_tiles = Vec::with_capacity(cols * rows);
        for ty in s.cpu_ty0..=s.cpu_ty1 {
            for tx in s.cpu_tx0..=s.cpu_tx1 {
                let idx = cpu_coord_index[&TileCoord::new(tx, ty)];
                local_tiles.push(cpu_tiles[idx].clone());
            }
        }
        let grid = TileGrid {
            tx0: s.cpu_tx0,
            ty0: s.cpu_ty0,
            cols,
            tiles: local_tiles,
        };
        let rgba8 = assemble_padded_gpu_tile_1to1(&grid, s.x0_lvl, s.y0_lvl, lvl_dim);
        (
            (s.gpu_tx, s.gpu_ty),
            PaddedGpuTileData {
                content_width: s.content_width,
                content_height: s.content_height,
                rgba8,
            },
        )
    };

    let out = if specs.len() >= 2 {
        specs.par_iter().map(assemble_one).collect()
    } else {
        specs.iter().map(assemble_one).collect()
    };
    Some(out)
}

/// Premultiplied-alpha-safe 2×2 box average of 4 Straight RGBA8 samples.
#[inline]
pub(crate) fn average_4_straight_rgba(a: [u8; 4], b: [u8; 4], c: [u8; 4], d: [u8; 4]) -> [u8; 4] {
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

/// Renders a downscaled straight-RGBA8 composite `(pw, ph, doc_revision, rgba8)` of `doc_id`
/// fitting within `max_dim × max_dim` without holding `SharedDocumentStore` across compositing.
pub fn render_document_preview_rgba(
    store: &crate::document::SharedDocumentStore,
    doc_id: DocumentId,
    max_dim: u32,
) -> Option<(u32, u32, u64, Vec<u8>)> {
    if max_dim == 0 {
        return None;
    }
    let snap = {
        let guard = store.read().ok()?;
        guard.get(doc_id)?.render_snapshot()
    };
    let cw = snap.canvas_width.max(1);
    let ch = snap.canvas_height.max(1);
    let max_side = cw.max(ch);
    let (pw, ph) = if max_side <= max_dim {
        (cw, ch)
    } else {
        let scale = max_side as f32 / max_dim as f32;
        (
            ((cw as f32 / scale).round() as u32).clamp(1, max_dim),
            ((ch as f32 / scale).round() as u32).clamp(1, max_dim),
        )
    };
    let rgba8 = if pw == cw && ph == ch {
        let mut buf = vec![0u8; (pw as usize) * (ph as usize) * 4];
        snap.composite_rect(0, 0, pw, ph, &mut buf);
        buf
    } else {
        let mut cache = CpuCompositeCache::new(16 * 1024 * 1024);
        composite_overview_rgba_snapshot(&snap, &mut cache, [pw, ph], None)?
    };
    Some((pw, ph, snap.doc_revision, rgba8))
}

/// Composite the full base overview (`<= 1024×1024`) incrementally from LOD-native `256×256` CPU
/// tiles without ever allocating a full-resolution canvas buffer or thrashing LOD-0 cache.
pub fn composite_overview_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
) -> Vec<u8> {
    let snap = doc.render_snapshot();
    composite_overview_rgba_snapshot(&snap, cache, overview_size, None).unwrap_or_default()
}

/// Lock-free snapshot version of [`composite_overview_rgba`] with cooperative cancellation.
pub fn composite_overview_rgba_snapshot(
    snap: &DocumentRenderSnapshot,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
    cancel: Option<CancelToken<'_>>,
) -> Option<Vec<u8>> {
    let ow = overview_size[0].max(1);
    let oh = overview_size[1].max(1);
    composite_overview_region_rgba_snapshot(snap, cache, [ow, oh], [0, 0, ow, oh], cancel)
}

/// Composite only the overview sub-rectangle corresponding to a dirty canvas rect `[x0, y0, x1, y1]`,
/// suitable for incremental `TiledViewportPool::update_overview_partial`.
pub fn composite_overview_subrect_rgba(
    doc: &EditorDocument,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
    dirty_canvas_rect: [u32; 4],
) -> Option<OverviewSubrectData> {
    let snap = doc.render_snapshot();
    composite_overview_subrect_rgba_snapshot(&snap, cache, overview_size, dirty_canvas_rect, None)
}

/// Lock-free snapshot version of [`composite_overview_subrect_rgba`] with cooperative cancellation.
pub fn composite_overview_subrect_rgba_snapshot(
    snap: &DocumentRenderSnapshot,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
    dirty_canvas_rect: [u32; 4],
    cancel: Option<CancelToken<'_>>,
) -> Option<OverviewSubrectData> {
    let ow = overview_size[0].max(1);
    let oh = overview_size[1].max(1);
    let cw = snap.canvas_width.max(1) as f64;
    let ch = snap.canvas_height.max(1) as f64;

    let [cx0, cy0, cx1, cy1] = dirty_canvas_rect;
    if cx0 >= cx1 || cy0 >= cy1 {
        return None;
    }
    let ox0 = (((cx0 as f64) / cw) * (ow as f64)).floor().max(0.0) as u32;
    let oy0 = (((cy0 as f64) / ch) * (oh as f64)).floor().max(0.0) as u32;
    let ox1 = ((((cx1 as f64) / cw) * (ow as f64)).ceil() as u32).clamp(ox0 + 1, ow);
    let oy1 = ((((cy1 as f64) / ch) * (oh as f64)).ceil() as u32).clamp(oy0 + 1, oh);

    let rgba8 = composite_overview_region_rgba_snapshot(
        snap,
        cache,
        [ow, oh],
        [ox0, oy0, ox1, oy1],
        cancel,
    )?;
    Some(OverviewSubrectData {
        pos: [ox0 as usize, oy0 as usize],
        size: [ox1 - ox0, oy1 - oy0],
        rgba8,
    })
}

fn composite_overview_region_rgba_snapshot(
    snap: &DocumentRenderSnapshot,
    cache: &mut CpuCompositeCache,
    overview_size: [u32; 2],
    ov_rect: [u32; 4],
    cancel: Option<CancelToken<'_>>,
) -> Option<Vec<u8>> {
    let [ow, oh] = overview_size;
    let [ox0, oy0, ox1, oy1] = ov_rect;
    let rw = (ox1 - ox0) as usize;
    let rh = (oy1 - oy0) as usize;
    let mut out = vec![0u8; rw * rh * 4];

    // Pick the coarsest LOD level (`<= 1024×1024`, at most 4×4 = 16 tiles even for 16K!)
    let level_dims = build_level_dims(snap.canvas_width, snap.canvas_height);
    let ov_lod = (level_dims.len() - 1) as u8;
    let lvl_dim = level_dims[usize::from(ov_lod)];
    let lw = lvl_dim[0].max(1) as f64;
    let lh = lvl_dim[1].max(1) as f64;
    let lw_i = i64::from(lvl_dim[0].max(1));
    let lh_i = i64::from(lvl_dim[1].max(1));

    // Determine intersecting 256×256 CPU tiles at `ov_lod`
    let lx_min = ((((ox0 as f64) + 0.5) * lw / (ow as f64)).floor() as i64).clamp(0, lw_i - 1);
    let ly_min = ((((oy0 as f64) + 0.5) * lh / (oh as f64)).floor() as i64).clamp(0, lh_i - 1);
    let lx_max = ((((ox1.saturating_sub(1) as f64) + 0.5) * lw / (ow as f64)).floor() as i64)
        .clamp(0, lw_i - 1);
    let ly_max = ((((oy1.saturating_sub(1) as f64) + 0.5) * lh / (oh as f64)).floor() as i64)
        .clamp(0, lh_i - 1);

    let cpu_tx0 = lx_min.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_ty0 = ly_min.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_tx1 = lx_max.div_euclid(CPU_TILE_SIZE_I64) as i32;
    let cpu_ty1 = ly_max.div_euclid(CPU_TILE_SIZE_I64) as i32;

    let cols = (cpu_tx1 - cpu_tx0 + 1) as usize;
    let rows = (cpu_ty1 - cpu_ty0 + 1) as usize;
    let mut coords = Vec::with_capacity(cols * rows);
    for ty in cpu_ty0..=cpu_ty1 {
        for tx in cpu_tx0..=cpu_tx1 {
            coords.push(TileCoord::new(tx, ty));
        }
    }

    let tiles = cache.get_or_composite_tiles_lod_batch(snap, ov_lod, &coords, cancel)?;
    let grid = TileGrid {
        tx0: cpu_tx0,
        ty0: cpu_ty0,
        cols,
        tiles,
    };

    let cpu_side = CPU_TILE_SIZE as usize;
    for y in oy0..oy1 {
        let cy = ((((y as f64) + 0.5) * lh / (oh as f64)).floor() as i64).clamp(0, lh_i - 1);
        let ty = cy.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ly = cy.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let row_dst = ((y - oy0) as usize) * rw * 4;

        for x in ox0..ox1 {
            let cx = ((((x as f64) + 0.5) * lw / (ow as f64)).floor() as i64).clamp(0, lw_i - 1);
            let tx = cx.div_euclid(CPU_TILE_SIZE_I64) as i32;
            let lx = cx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
            let buf = grid.get(tx, ty);
            let src = (ly * cpu_side + lx) * 4;
            let dst = row_dst + ((x - ox0) as usize) * 4;
            out[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
        }
    }
    Some(out)
}
