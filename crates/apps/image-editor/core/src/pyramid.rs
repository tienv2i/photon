//! Lazy, incremental, content-addressed Mipmap Tile Pyramid (`LOD 1..=7`) and LOD-native
//! multi-layer compositing (`Phase P2`: Krita-style Instant Preview).
//!
//! Design properties:
//! - **Zero mutation of `EditorDocument`**: mipmap tiles are cached off-document inside
//!   [`TileMipCache`], keyed by the 4 child `(ptr_id, revision)` pairs.
//! - **100% Lazy & Sparse**: mip tiles are only built for the LODs and coordinates actually
//!   requested by the viewport or overview; all-empty quadrants allocate 0 bytes.
//! - **100% Incremental**: editing 1 `LOD 0` tile invalidates only its 1 parent at `LOD 1`,
//!   1 grandparent at `LOD 2`, etc.; `MoveLayer`, `SetOpacity`, `SetBlendMode`, and
//!   `SetVisibility` cause **0 mip rebuilds**.
//! - **Multi-core parallel**: missing mip tiles at each level are downsampled in parallel via
//!   `rayon`, and composite tiles are blended directly at `LOD k` (e.g. `16` tiles instead of
//!   `4096` for a `16384×16384` Fit-to-View).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use editor_protocol::BlendMode;
use rayon::prelude::*;

use crate::blend::{blend_mode_straight_fast, blend_normal_straight_fast, find_clip_base_index};
use crate::compositor::average_4_straight_rgba;
use crate::document::Layer;
use crate::tile::{
    CPU_TILE_MASK_BYTES, CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord,
    TiledMask, TiledSurface,
};

const INV_255: f32 = 1.0 / 255.0;
const HALF_TILE: usize = (CPU_TILE_SIZE as usize) / 2;

type TileIdPair = (usize, u64);
type MipTileRef = (Arc<Vec<u8>>, TileIdPair);
type ChildTileSlots = [Option<Arc<Vec<u8>>>; 4];

/// Content-addressed key for a downsampled `256×256` RGBA8 mip tile: the 4 child `(ptr, rev)` IDs
/// in `[top-left, top-right, bottom-left, bottom-right]` order (`(0, 0)` = absent/transparent).
type RgbaMipKey = [TileIdPair; 4];

/// Content-addressed key for a downsampled `256×256` A8 mask mip tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaskMipKey {
    default_val: u8,
    children: [TileIdPair; 4],
}

struct CachedMipEntry {
    id: u64,
    data: Arc<Vec<u8>>,
    last_used_tick: u64,
}

/// Bounded LRU cache of lazily generated `LOD >= 1` layer & mask mipmap tiles.
pub struct TileMipCache {
    rgba_tiles: HashMap<RgbaMipKey, CachedMipEntry>,
    rgba_lru: VecDeque<(RgbaMipKey, u64)>,
    mask_tiles: HashMap<MaskMipKey, CachedMipEntry>,
    mask_lru: VecDeque<(MaskMipKey, u64)>,
    next_id: u64,
    tick: u64,
    max_rgba_tiles: usize,
    max_mask_tiles: usize,
    pub mip_tiles_built: u64,
}

impl TileMipCache {
    pub fn new(budget_bytes: u64) -> Self {
        let max_rgba_tiles =
            ((budget_bytes / (CPU_TILE_RGBA_BYTES as u64)) as usize).clamp(32, 4096);
        let max_mask_tiles =
            ((budget_bytes / 4 / (CPU_TILE_MASK_BYTES as u64)) as usize).clamp(32, 4096);
        Self {
            rgba_tiles: HashMap::new(),
            rgba_lru: VecDeque::new(),
            mask_tiles: HashMap::new(),
            mask_lru: VecDeque::new(),
            next_id: 1,
            tick: 0,
            max_rgba_tiles,
            max_mask_tiles,
            mip_tiles_built: 0,
        }
    }

    pub fn set_budget_bytes(&mut self, budget_bytes: u64) {
        self.max_rgba_tiles =
            ((budget_bytes / (CPU_TILE_RGBA_BYTES as u64)) as usize).clamp(32, 4096);
        self.max_mask_tiles =
            ((budget_bytes / 4 / (CPU_TILE_MASK_BYTES as u64)) as usize).clamp(32, 4096);
        self.enforce_rgba_budget();
        self.enforce_mask_budget();
    }

    pub fn clear(&mut self) {
        self.rgba_tiles.clear();
        self.rgba_lru.clear();
        self.mask_tiles.clear();
        self.mask_lru.clear();
    }

    pub fn cached_rgba_tiles(&self) -> usize {
        self.rgba_tiles.len()
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn enforce_rgba_budget(&mut self) {
        while self.rgba_tiles.len() > self.max_rgba_tiles {
            if let Some((k, ts)) = self.rgba_lru.pop_front() {
                if self
                    .rgba_tiles
                    .get(&k)
                    .is_some_and(|e| e.last_used_tick == ts)
                {
                    self.rgba_tiles.remove(&k);
                }
            } else {
                break;
            }
        }
        let cap = (self.max_rgba_tiles * 4).max(256);
        if self.rgba_lru.len() > cap {
            let map = &self.rgba_tiles;
            self.rgba_lru
                .retain(|(k, ts)| map.get(k).is_some_and(|e| e.last_used_tick == *ts));
        }
    }

    fn enforce_mask_budget(&mut self) {
        while self.mask_tiles.len() > self.max_mask_tiles {
            if let Some((k, ts)) = self.mask_lru.pop_front() {
                if self
                    .mask_tiles
                    .get(&k)
                    .is_some_and(|e| e.last_used_tick == ts)
                {
                    self.mask_tiles.remove(&k);
                }
            } else {
                break;
            }
        }
        let cap = (self.max_mask_tiles * 4).max(256);
        if self.mask_lru.len() > cap {
            let map = &self.mask_tiles;
            self.mask_lru
                .retain(|(k, ts)| map.get(k).is_some_and(|e| e.last_used_tick == *ts));
        }
    }

    /// Resolve `(Arc<Vec<u8>>, id_pair)` for a `TiledSurface` at `(lod, coord)` without mutating
    /// the cache (must be called after [`Self::prepare_layers_for_rect`] or on already-cached mips).
    pub fn get_surface_tile_readonly(
        &self,
        surf: &TiledSurface,
        lod: u8,
        coord: TileCoord,
    ) -> Option<MipTileRef> {
        if lod == 0 {
            return surf
                .get_tile(coord)
                .map(|e| (e.data.clone(), (e.ptr_id(), e.revision)));
        }
        let c00 = self.get_surface_tile_readonly(
            surf,
            lod - 1,
            TileCoord::new(coord.tx * 2, coord.ty * 2),
        );
        let c10 = self.get_surface_tile_readonly(
            surf,
            lod - 1,
            TileCoord::new(coord.tx * 2 + 1, coord.ty * 2),
        );
        let c01 = self.get_surface_tile_readonly(
            surf,
            lod - 1,
            TileCoord::new(coord.tx * 2, coord.ty * 2 + 1),
        );
        let c11 = self.get_surface_tile_readonly(
            surf,
            lod - 1,
            TileCoord::new(coord.tx * 2 + 1, coord.ty * 2 + 1),
        );
        let key: RgbaMipKey = [
            c00.as_ref().map_or((0, 0), |(_, id)| *id),
            c10.as_ref().map_or((0, 0), |(_, id)| *id),
            c01.as_ref().map_or((0, 0), |(_, id)| *id),
            c11.as_ref().map_or((0, 0), |(_, id)| *id),
        ];
        if key == [(0, 0); 4] {
            return None;
        }
        self.rgba_tiles
            .get(&key)
            .map(|e| (e.data.clone(), (Arc::as_ptr(&e.data) as usize, e.id)))
    }

    /// Resolve `(Arc<Vec<u8>>, id_pair)` for a `TiledMask` at `(lod, coord)` without mutating.
    pub fn get_mask_tile_readonly(
        &self,
        mask: &TiledMask,
        lod: u8,
        coord: TileCoord,
    ) -> Option<MipTileRef> {
        if lod == 0 {
            return mask
                .get_tile(coord)
                .map(|e| (e.data.clone(), (e.ptr_id(), e.revision)));
        }
        let c00 =
            self.get_mask_tile_readonly(mask, lod - 1, TileCoord::new(coord.tx * 2, coord.ty * 2));
        let c10 = self.get_mask_tile_readonly(
            mask,
            lod - 1,
            TileCoord::new(coord.tx * 2 + 1, coord.ty * 2),
        );
        let c01 = self.get_mask_tile_readonly(
            mask,
            lod - 1,
            TileCoord::new(coord.tx * 2, coord.ty * 2 + 1),
        );
        let c11 = self.get_mask_tile_readonly(
            mask,
            lod - 1,
            TileCoord::new(coord.tx * 2 + 1, coord.ty * 2 + 1),
        );
        let children = [
            c00.as_ref().map_or((0, 0), |(_, id)| *id),
            c10.as_ref().map_or((0, 0), |(_, id)| *id),
            c01.as_ref().map_or((0, 0), |(_, id)| *id),
            c11.as_ref().map_or((0, 0), |(_, id)| *id),
        ];
        if children == [(0, 0); 4] {
            return None;
        }
        let key = MaskMipKey {
            default_val: mask.default_value(),
            children,
        };
        self.mask_tiles
            .get(&key)
            .map(|e| (e.data.clone(), (Arc::as_ptr(&e.data) as usize, e.id)))
    }

    /// Lazily build (in parallel across CPU cores via `rayon`) all missing mipmap tiles for all
    /// visible layers overlapping `lod_rect = [x0_lod, y0_lod, x1_lod, y1_lod]` at `lod`.
    pub fn prepare_layers_for_rect(
        &mut self,
        layers: &[Layer],
        lod: u8,
        x0_lod: i64,
        y0_lod: i64,
        x1_lod: i64,
        y1_lod: i64,
    ) {
        if lod == 0 || x0_lod >= x1_lod || y0_lod >= y1_lod {
            return;
        }
        for (idx, layer) in layers.iter().enumerate() {
            if !layer.meta.visible || layer.meta.effective_opacity() <= 1e-5 {
                continue;
            }
            if let Some(surf) = layer.render_surface() {
                self.prepare_surface_for_canvas_rect(
                    surf,
                    layer.meta.offset_x,
                    layer.meta.offset_y,
                    lod,
                    x0_lod,
                    y0_lod,
                    x1_lod,
                    y1_lod,
                );
            }
            if layer.meta.mask_enabled
                && let Some(mask) = &layer.mask
            {
                self.prepare_mask_for_canvas_rect(
                    mask,
                    layer.meta.mask_offset_x,
                    layer.meta.mask_offset_y,
                    lod,
                    x0_lod,
                    y0_lod,
                    x1_lod,
                    y1_lod,
                );
            }
            // If this layer is clipped, ensure its clip base's surface & mask mips are also prepared
            if layer.meta.clipped_to_below
                && let Some(base_idx) = find_clip_base_index(layers, idx)
            {
                let base = &layers[base_idx];
                if let Some(surf) = base.render_surface() {
                    self.prepare_surface_for_canvas_rect(
                        surf,
                        base.meta.offset_x,
                        base.meta.offset_y,
                        lod,
                        x0_lod,
                        y0_lod,
                        x1_lod,
                        y1_lod,
                    );
                }
                if base.meta.mask_enabled
                    && let Some(mask) = &base.mask
                {
                    self.prepare_mask_for_canvas_rect(
                        mask,
                        base.meta.mask_offset_x,
                        base.meta.mask_offset_y,
                        lod,
                        x0_lod,
                        y0_lod,
                        x1_lod,
                        y1_lod,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_surface_for_canvas_rect(
        &mut self,
        surf: &TiledSurface,
        offset_x: i32,
        offset_y: i32,
        target_lod: u8,
        x0_lod: i64,
        y0_lod: i64,
        x1_lod: i64,
        y1_lod: i64,
    ) {
        if surf.is_empty() || target_lod == 0 {
            return;
        }
        let Some([bx0, by0, bx1, by1]) =
            surface_lod_canvas_bounds(surf, offset_x, offset_y, target_lod)
        else {
            return;
        };
        let ix0 = x0_lod.max(bx0);
        let iy0 = y0_lod.max(by0);
        let ix1 = x1_lod.min(bx1);
        let iy1 = y1_lod.min(by1);
        if ix0 >= ix1 || iy0 >= iy1 {
            return;
        }
        let off_x = i64::from(offset_x) >> target_lod;
        let off_y = i64::from(offset_y) >> target_lod;
        let tx0 = (ix0 - off_x).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty0 = (iy0 - off_y).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let tx1 = (ix1 - off_x - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty1 = (iy1 - off_y - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;

        // Collect all non-empty target tile coords at each level bottom-up (`1..=target_lod`)
        // using the sparse `surf.tiles()` keys so we never touch empty space!
        let mut level_coords: Vec<HashSet<TileCoord>> =
            vec![HashSet::new(); usize::from(target_lod)];
        for &c0 in surf.tiles().keys() {
            let ct = TileCoord::new(c0.tx >> target_lod, c0.ty >> target_lod);
            if ct.tx >= tx0 && ct.tx <= tx1 && ct.ty >= ty0 && ct.ty <= ty1 {
                for lvl in 1..=target_lod {
                    level_coords[usize::from(lvl - 1)]
                        .insert(TileCoord::new(c0.tx >> lvl, c0.ty >> lvl));
                }
            }
        }

        for lvl in 1..=target_lod {
            let coords = &level_coords[usize::from(lvl - 1)];
            if coords.is_empty() {
                continue;
            }
            let mut to_build: Vec<(RgbaMipKey, ChildTileSlots)> = Vec::new();
            let mut hit_keys: Vec<RgbaMipKey> = Vec::new();
            let mut seen_keys: HashSet<RgbaMipKey> = HashSet::new();

            for &coord in coords {
                let c00 = self.get_surface_tile_readonly(
                    surf,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2, coord.ty * 2),
                );
                let c10 = self.get_surface_tile_readonly(
                    surf,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2 + 1, coord.ty * 2),
                );
                let c01 = self.get_surface_tile_readonly(
                    surf,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2, coord.ty * 2 + 1),
                );
                let c11 = self.get_surface_tile_readonly(
                    surf,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2 + 1, coord.ty * 2 + 1),
                );
                let key: RgbaMipKey = [
                    c00.as_ref().map_or((0, 0), |(_, id)| *id),
                    c10.as_ref().map_or((0, 0), |(_, id)| *id),
                    c01.as_ref().map_or((0, 0), |(_, id)| *id),
                    c11.as_ref().map_or((0, 0), |(_, id)| *id),
                ];
                if key == [(0, 0); 4] {
                    continue;
                }
                if self.rgba_tiles.contains_key(&key) {
                    hit_keys.push(key);
                } else if seen_keys.insert(key) {
                    to_build.push((
                        key,
                        [
                            c00.map(|(d, _)| d),
                            c10.map(|(d, _)| d),
                            c01.map(|(d, _)| d),
                            c11.map(|(d, _)| d),
                        ],
                    ));
                }
            }

            // Touch LRU for hits
            for k in hit_keys {
                let ts = self.next_tick();
                if let Some(e) = self.rgba_tiles.get_mut(&k) {
                    e.last_used_tick = ts;
                    self.rgba_lru.push_back((k, ts));
                }
            }

            if !to_build.is_empty() {
                let built: Vec<(RgbaMipKey, Vec<u8>)> = if to_build.len() >= 2 {
                    to_build
                        .into_par_iter()
                        .map(|(key, children)| {
                            let buf = downsample_4_rgba_tiles(
                                children[0].as_deref().map(Vec::as_slice),
                                children[1].as_deref().map(Vec::as_slice),
                                children[2].as_deref().map(Vec::as_slice),
                                children[3].as_deref().map(Vec::as_slice),
                            );
                            (key, buf)
                        })
                        .collect()
                } else {
                    to_build
                        .into_iter()
                        .map(|(key, children)| {
                            let buf = downsample_4_rgba_tiles(
                                children[0].as_deref().map(Vec::as_slice),
                                children[1].as_deref().map(Vec::as_slice),
                                children[2].as_deref().map(Vec::as_slice),
                                children[3].as_deref().map(Vec::as_slice),
                            );
                            (key, buf)
                        })
                        .collect()
                };

                for (key, buf) in built {
                    let id = self.alloc_id();
                    let ts = self.next_tick();
                    self.rgba_tiles.insert(
                        key,
                        CachedMipEntry {
                            id,
                            data: Arc::new(buf),
                            last_used_tick: ts,
                        },
                    );
                    self.rgba_lru.push_back((key, ts));
                    self.mip_tiles_built += 1;
                }
                self.enforce_rgba_budget();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_mask_for_canvas_rect(
        &mut self,
        mask: &TiledMask,
        mask_offset_x: i32,
        mask_offset_y: i32,
        target_lod: u8,
        x0_lod: i64,
        y0_lod: i64,
        x1_lod: i64,
        y1_lod: i64,
    ) {
        if mask.tile_count() == 0 || target_lod == 0 {
            return;
        }
        let off_x = i64::from(mask_offset_x) >> target_lod;
        let off_y = i64::from(mask_offset_y) >> target_lod;
        let tx0 = (x0_lod - off_x).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty0 = (y0_lod - off_y).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let tx1 = (x1_lod - off_x - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty1 = (y1_lod - off_y - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;

        let mut level_coords: Vec<HashSet<TileCoord>> =
            vec![HashSet::new(); usize::from(target_lod)];
        for &c0 in mask.tiles().keys() {
            let ct = TileCoord::new(c0.tx >> target_lod, c0.ty >> target_lod);
            if ct.tx >= tx0 && ct.tx <= tx1 && ct.ty >= ty0 && ct.ty <= ty1 {
                for lvl in 1..=target_lod {
                    level_coords[usize::from(lvl - 1)]
                        .insert(TileCoord::new(c0.tx >> lvl, c0.ty >> lvl));
                }
            }
        }

        let default_val = mask.default_value();
        for lvl in 1..=target_lod {
            let coords = &level_coords[usize::from(lvl - 1)];
            if coords.is_empty() {
                continue;
            }
            let mut to_build: Vec<(MaskMipKey, ChildTileSlots)> = Vec::new();
            let mut hit_keys: Vec<MaskMipKey> = Vec::new();
            let mut seen_keys: HashSet<MaskMipKey> = HashSet::new();

            for &coord in coords {
                let c00 = self.get_mask_tile_readonly(
                    mask,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2, coord.ty * 2),
                );
                let c10 = self.get_mask_tile_readonly(
                    mask,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2 + 1, coord.ty * 2),
                );
                let c01 = self.get_mask_tile_readonly(
                    mask,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2, coord.ty * 2 + 1),
                );
                let c11 = self.get_mask_tile_readonly(
                    mask,
                    lvl - 1,
                    TileCoord::new(coord.tx * 2 + 1, coord.ty * 2 + 1),
                );
                let children = [
                    c00.as_ref().map_or((0, 0), |(_, id)| *id),
                    c10.as_ref().map_or((0, 0), |(_, id)| *id),
                    c01.as_ref().map_or((0, 0), |(_, id)| *id),
                    c11.as_ref().map_or((0, 0), |(_, id)| *id),
                ];
                if children == [(0, 0); 4] {
                    continue;
                }
                let key = MaskMipKey {
                    default_val,
                    children,
                };
                if self.mask_tiles.contains_key(&key) {
                    hit_keys.push(key);
                } else if seen_keys.insert(key) {
                    to_build.push((
                        key,
                        [
                            c00.map(|(d, _)| d),
                            c10.map(|(d, _)| d),
                            c01.map(|(d, _)| d),
                            c11.map(|(d, _)| d),
                        ],
                    ));
                }
            }

            for k in hit_keys {
                let ts = self.next_tick();
                if let Some(e) = self.mask_tiles.get_mut(&k) {
                    e.last_used_tick = ts;
                    self.mask_lru.push_back((k, ts));
                }
            }

            if !to_build.is_empty() {
                let built: Vec<(MaskMipKey, Vec<u8>)> = to_build
                    .into_par_iter()
                    .map(|(key, children)| {
                        let buf = downsample_4_mask_tiles(
                            default_val,
                            children[0].as_deref().map(Vec::as_slice),
                            children[1].as_deref().map(Vec::as_slice),
                            children[2].as_deref().map(Vec::as_slice),
                            children[3].as_deref().map(Vec::as_slice),
                        );
                        (key, buf)
                    })
                    .collect();

                for (key, buf) in built {
                    let id = self.alloc_id();
                    let ts = self.next_tick();
                    self.mask_tiles.insert(
                        key,
                        CachedMipEntry {
                            id,
                            data: Arc::new(buf),
                            last_used_tick: ts,
                        },
                    );
                    self.mask_lru.push_back((key, ts));
                    self.mip_tiles_built += 1;
                }
                self.enforce_mask_budget();
            }
        }
    }
}

/// Downsample 4 `256×256` Straight-RGBA8 child tiles into 1 `256×256` parent mip tile
/// (`[0..128, 0..128]`, `[128..256, 0..128]`, `[0..128, 128..256]`, `[128..256, 128..256]`).
fn downsample_4_rgba_tiles(
    c00: Option<&[u8]>,
    c10: Option<&[u8]>,
    c01: Option<&[u8]>,
    c11: Option<&[u8]>,
) -> Vec<u8> {
    let mut out = vec![0u8; CPU_TILE_RGBA_BYTES];
    let quadrants: [(Option<&[u8]>, usize, usize); 4] = [
        (c00, 0, 0),
        (c10, HALF_TILE, 0),
        (c01, 0, HALF_TILE),
        (c11, HALF_TILE, HALF_TILE),
    ];
    let stride = (CPU_TILE_SIZE as usize) * 4;

    for (src_opt, dst_x0, dst_y0) in quadrants {
        let Some(src) = src_opt else {
            continue;
        };
        for dy in 0..HALF_TILE {
            let sy0 = dy * 2 * stride;
            let sy1 = sy0 + stride;
            let dst_row = (dst_y0 + dy) * stride + dst_x0 * 4;
            for dx in 0..HALF_TILE {
                let sx = dx * 8;
                let a = [
                    src[sy0 + sx],
                    src[sy0 + sx + 1],
                    src[sy0 + sx + 2],
                    src[sy0 + sx + 3],
                ];
                let b = [
                    src[sy0 + sx + 4],
                    src[sy0 + sx + 5],
                    src[sy0 + sx + 6],
                    src[sy0 + sx + 7],
                ];
                let c = [
                    src[sy1 + sx],
                    src[sy1 + sx + 1],
                    src[sy1 + sx + 2],
                    src[sy1 + sx + 3],
                ];
                let d = [
                    src[sy1 + sx + 4],
                    src[sy1 + sx + 5],
                    src[sy1 + sx + 6],
                    src[sy1 + sx + 7],
                ];
                let avg = if a[3] == 255 && b[3] == 255 && c[3] == 255 && d[3] == 255 {
                    [
                        ((u16::from(a[0])
                            + u16::from(b[0])
                            + u16::from(c[0])
                            + u16::from(d[0])
                            + 2)
                            >> 2) as u8,
                        ((u16::from(a[1])
                            + u16::from(b[1])
                            + u16::from(c[1])
                            + u16::from(d[1])
                            + 2)
                            >> 2) as u8,
                        ((u16::from(a[2])
                            + u16::from(b[2])
                            + u16::from(c[2])
                            + u16::from(d[2])
                            + 2)
                            >> 2) as u8,
                        255,
                    ]
                } else {
                    average_4_straight_rgba(a, b, c, d)
                };
                let dst_off = dst_row + dx * 4;
                out[dst_off..dst_off + 4].copy_from_slice(&avg);
            }
        }
    }
    out
}

/// Downsample 4 `256×256` A8 mask child tiles into 1 `256×256` parent mask mip tile.
fn downsample_4_mask_tiles(
    default_val: u8,
    c00: Option<&[u8]>,
    c10: Option<&[u8]>,
    c01: Option<&[u8]>,
    c11: Option<&[u8]>,
) -> Vec<u8> {
    let mut out = vec![default_val; CPU_TILE_MASK_BYTES];
    let quadrants: [(Option<&[u8]>, usize, usize); 4] = [
        (c00, 0, 0),
        (c10, HALF_TILE, 0),
        (c01, 0, HALF_TILE),
        (c11, HALF_TILE, HALF_TILE),
    ];
    let stride = CPU_TILE_SIZE as usize;

    for (src_opt, dst_x0, dst_y0) in quadrants {
        let Some(src) = src_opt else {
            continue;
        };
        for dy in 0..HALF_TILE {
            let sy0 = dy * 2 * stride;
            let sy1 = sy0 + stride;
            let dst_row = (dst_y0 + dy) * stride + dst_x0;
            for dx in 0..HALF_TILE {
                let sx = dx * 2;
                let sum = u16::from(src[sy0 + sx])
                    + u16::from(src[sy0 + sx + 1])
                    + u16::from(src[sy1 + sx])
                    + u16::from(src[sy1 + sx + 1]);
                out[dst_row + dx] = ((sum + 2) >> 2) as u8;
            }
        }
    }
    out
}

/// Compute a `TiledSurface`'s canvas-space bounding box in `LOD k` pixel coordinates.
fn surface_lod_canvas_bounds(
    surf: &TiledSurface,
    offset_x: i32,
    offset_y: i32,
    lod: u8,
) -> Option<[i64; 4]> {
    let [lx0, ly0, lx1, ly1] = surf.bounds_px()?;
    let scale = 1i64 << u32::from(lod);
    let min_tx = i64::from(lx0).div_euclid(CPU_TILE_SIZE_I64 * scale);
    let min_ty = i64::from(ly0).div_euclid(CPU_TILE_SIZE_I64 * scale);
    let max_tx = (i64::from(lx1) - 1).div_euclid(CPU_TILE_SIZE_I64 * scale);
    let max_ty = (i64::from(ly1) - 1).div_euclid(CPU_TILE_SIZE_I64 * scale);
    let off_x = i64::from(offset_x) >> lod;
    let off_y = i64::from(offset_y) >> lod;
    Some([
        min_tx * CPU_TILE_SIZE_I64 + off_x,
        min_ty * CPU_TILE_SIZE_I64 + off_y,
        (max_tx + 1) * CPU_TILE_SIZE_I64 + off_x,
        (max_ty + 1) * CPU_TILE_SIZE_I64 + off_y,
    ])
}

struct CachedLodMaskReader<'a> {
    mask: &'a TiledMask,
    mip_cache: &'a TileMipCache,
    lod: u8,
    default_val: u8,
    cached_coord: Option<TileCoord>,
    cached_data: Option<Arc<Vec<u8>>>,
}

impl<'a> CachedLodMaskReader<'a> {
    fn new(mask: &'a TiledMask, mip_cache: &'a TileMipCache, lod: u8) -> Self {
        Self {
            mask,
            mip_cache,
            lod,
            default_val: mask.default_value(),
            cached_coord: None,
            cached_data: None,
        }
    }

    #[inline(always)]
    fn get_alpha(&mut self, lx: i64, ly: i64) -> u8 {
        let tx = lx.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty = ly.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let coord = TileCoord::new(tx, ty);
        if self.cached_coord != Some(coord) {
            self.cached_coord = Some(coord);
            self.cached_data = self
                .mip_cache
                .get_mask_tile_readonly(self.mask, self.lod, coord)
                .map(|(d, _)| d);
        }
        match &self.cached_data {
            Some(buf) => {
                let x = lx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
                let y = ly.rem_euclid(CPU_TILE_SIZE_I64) as usize;
                buf[y * (CPU_TILE_SIZE as usize) + x]
            }
            None => self.default_val,
        }
    }
}

struct CachedLodClipBaseReader<'a> {
    surf: &'a TiledSurface,
    mip_cache: &'a TileMipCache,
    lod: u8,
    off_x: i64,
    off_y: i64,
    opacity: f32,
    mask: Option<(CachedLodMaskReader<'a>, i64, i64)>,
    cached_coord: Option<TileCoord>,
    cached_data: Option<Arc<Vec<u8>>>,
}

impl<'a> CachedLodClipBaseReader<'a> {
    fn new(base: &'a Layer, mip_cache: &'a TileMipCache, lod: u8) -> Option<Self> {
        let surf = base.render_surface()?;
        let mask = if base.meta.mask_enabled {
            base.mask.as_ref().map(|m| {
                (
                    CachedLodMaskReader::new(m, mip_cache, lod),
                    i64::from(base.meta.mask_offset_x) >> lod,
                    i64::from(base.meta.mask_offset_y) >> lod,
                )
            })
        } else {
            None
        };
        Some(Self {
            surf,
            mip_cache,
            lod,
            off_x: i64::from(base.meta.offset_x) >> lod,
            off_y: i64::from(base.meta.offset_y) >> lod,
            opacity: base.meta.effective_opacity(),
            mask,
            cached_coord: None,
            cached_data: None,
        })
    }

    #[inline(always)]
    fn get_alpha(&mut self, cx: i64, cy: i64) -> u8 {
        let lx = cx - self.off_x;
        let ly = cy - self.off_y;
        let tx = lx.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty = ly.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let coord = TileCoord::new(tx, ty);
        if self.cached_coord != Some(coord) {
            self.cached_coord = Some(coord);
            self.cached_data = self
                .mip_cache
                .get_surface_tile_readonly(self.surf, self.lod, coord)
                .map(|(d, _)| d);
        }
        let Some(buf) = &self.cached_data else {
            return 0;
        };
        let x = lx.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let y = ly.rem_euclid(CPU_TILE_SIZE_I64) as usize;
        let src_a = buf[(y * (CPU_TILE_SIZE as usize) + x) * 4 + 3];
        if src_a == 0 {
            return 0;
        }
        let mask_a = match &mut self.mask {
            Some((mr, mx, my)) => mr.get_alpha(cx - *mx, cy - *my),
            None => 255,
        };
        if mask_a == 0 {
            return 0;
        }
        let eff = (f32::from(src_a) * INV_255) * self.opacity * (f32::from(mask_a) * INV_255);
        (eff * 255.0).round().clamp(0.0, 255.0) as u8
    }
}

/// Composites `layers[range]` directly at `lod` (`lod >= 0`) onto an already-initialized `out_rgba`
/// buffer covering LOD-space rect `[x0_lod..x0_lod+w_lod, y0_lod..y0_lod+h_lod]`.
///
/// Requires [`TileMipCache::prepare_layers_for_rect`] to have been called for `lod > 0`.
#[allow(clippy::too_many_arguments)]
pub fn composite_layers_range_lod_onto(
    layers: &[Layer],
    range: Range<usize>,
    lod: u8,
    x0_lod: i32,
    y0_lod: i32,
    w_lod: u32,
    h_lod: u32,
    mip_cache: &TileMipCache,
    out_rgba: &mut [u8],
) {
    if lod == 0 {
        crate::blend::composite_layers_range_onto(
            layers, range, x0_lod, y0_lod, w_lod, h_lod, out_rgba,
        );
        return;
    }

    let expected = (w_lod as usize) * (h_lod as usize) * 4;
    if w_lod == 0 || h_lod == 0 || out_rgba.len() < expected {
        return;
    }

    let rect_x0 = i64::from(x0_lod);
    let rect_y0 = i64::from(y0_lod);
    let rect_x1 = rect_x0 + i64::from(w_lod);
    let rect_y1 = rect_y0 + i64::from(h_lod);
    let stride = (w_lod as usize) * 4;
    let tile_side = CPU_TILE_SIZE as usize;

    for idx in range {
        let Some(layer) = layers.get(idx) else {
            break;
        };
        if !layer.meta.visible || layer.meta.effective_opacity() <= 1e-5 {
            continue;
        }
        if let crate::document::LayerContent::Adjustment(spec) = &layer.content {
            let clip_base = if layer.meta.clipped_to_below {
                match find_clip_base_index(layers, idx) {
                    Some(base_idx) => Some(&layers[base_idx]),
                    None => continue,
                }
            } else {
                None
            };
            crate::blend::composite_adjustment_layer_onto(
                layer, spec, clip_base, rect_x0, rect_y0, w_lod, h_lod, lod, out_rgba,
            );
            continue;
        }
        let Some(surf) = layer.render_surface() else {
            continue;
        };
        let Some([bx0, by0, bx1, by1]) =
            surface_lod_canvas_bounds(surf, layer.meta.offset_x, layer.meta.offset_y, lod)
        else {
            continue;
        };
        let ix0 = rect_x0.max(bx0);
        let iy0 = rect_y0.max(by0);
        let ix1 = rect_x1.min(bx1);
        let iy1 = rect_y1.min(by1);
        if ix0 >= ix1 || iy0 >= iy1 {
            continue;
        }

        let clip_base = if layer.meta.clipped_to_below {
            match find_clip_base_index(layers, idx) {
                Some(base_idx) => Some(&layers[base_idx]),
                None => continue,
            }
        } else {
            None
        };

        let opacity = layer.meta.effective_opacity();
        let opacity_is_one = opacity >= 1.0 - 1e-5;
        let mode = layer.meta.blend_mode;
        let off_x = i64::from(layer.meta.offset_x) >> lod;
        let off_y = i64::from(layer.meta.offset_y) >> lod;
        let mask_opt = if layer.meta.mask_enabled {
            layer.mask.as_ref()
        } else {
            None
        };
        let mask_off_x = i64::from(layer.meta.mask_offset_x) >> lod;
        let mask_off_y = i64::from(layer.meta.mask_offset_y) >> lod;

        let tx0 = (ix0 - off_x).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty0 = (iy0 - off_y).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let tx1 = (ix1 - off_x - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty1 = (iy1 - off_y - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;

        if mask_opt.is_none() && clip_base.is_none() {
            for ty in ty0..=ty1 {
                let tile_cy0 = i64::from(ty) * CPU_TILE_SIZE_I64 + off_y;
                let sub_cy0 = iy0.max(tile_cy0);
                let sub_cy1 = iy1.min(tile_cy0 + CPU_TILE_SIZE_I64);
                for tx in tx0..=tx1 {
                    let Some((src_arc, _)) =
                        mip_cache.get_surface_tile_readonly(surf, lod, TileCoord::new(tx, ty))
                    else {
                        continue;
                    };
                    let src_data = src_arc.as_slice();
                    let tile_cx0 = i64::from(tx) * CPU_TILE_SIZE_I64 + off_x;
                    let sub_cx0 = ix0.max(tile_cx0);
                    let sub_cx1 = ix1.min(tile_cx0 + CPU_TILE_SIZE_I64);
                    let count = (sub_cx1 - sub_cx0) as usize;
                    let src_col0 = (sub_cx0 - tile_cx0) as usize;
                    let dst_col0 = (sub_cx0 - rect_x0) as usize;

                    for cy in sub_cy0..sub_cy1 {
                        let src_row = (cy - tile_cy0) as usize;
                        let src_start = (src_row * tile_side + src_col0) * 4;
                        let dst_start = ((cy - rect_y0) as usize) * stride + dst_col0 * 4;
                        let src_chunks = src_data[src_start..src_start + count * 4]
                            .as_chunks::<4>()
                            .0;
                        let dst_chunks = out_rgba[dst_start..dst_start + count * 4]
                            .as_chunks_mut::<4>()
                            .0;

                        if mode == BlendMode::Normal {
                            if opacity_is_one {
                                for (dst, &src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                                    let sa_u8 = src[3];
                                    if sa_u8 == 0 {
                                        continue;
                                    }
                                    if sa_u8 == 255 || dst[3] == 0 {
                                        *dst = src;
                                        continue;
                                    }
                                    blend_normal_straight_fast(
                                        dst,
                                        src,
                                        f32::from(sa_u8) * INV_255,
                                    );
                                }
                            } else {
                                let op_scale = opacity * INV_255;
                                for (dst, &src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                                    if src[3] == 0 {
                                        continue;
                                    }
                                    let sa = f32::from(src[3]) * op_scale;
                                    if sa <= 1e-5 {
                                        continue;
                                    }
                                    if dst[3] == 0 {
                                        *dst = [
                                            src[0],
                                            src[1],
                                            src[2],
                                            (sa * 255.0).round().clamp(0.0, 255.0) as u8,
                                        ];
                                        continue;
                                    }
                                    blend_normal_straight_fast(dst, src, sa);
                                }
                            }
                        } else {
                            let op_scale = opacity * INV_255;
                            for (dst, &src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                                if src[3] == 0 {
                                    continue;
                                }
                                let sa = f32::from(src[3]) * op_scale;
                                if sa <= 1e-5 {
                                    continue;
                                }
                                blend_mode_straight_fast(dst, src, sa, mode);
                            }
                        }
                    }
                }
            }
            continue;
        }

        // General path with mask / clipping at LOD k
        let mut mask_reader = mask_opt.map(|m| CachedLodMaskReader::new(m, mip_cache, lod));
        let mut clip_reader =
            clip_base.and_then(|b| CachedLodClipBaseReader::new(b, mip_cache, lod));
        if clip_base.is_some() && clip_reader.is_none() {
            continue;
        }
        let op_scale = opacity * INV_255;

        for ty in ty0..=ty1 {
            let tile_cy0 = i64::from(ty) * CPU_TILE_SIZE_I64 + off_y;
            let sub_cy0 = iy0.max(tile_cy0);
            let sub_cy1 = iy1.min(tile_cy0 + CPU_TILE_SIZE_I64);
            for tx in tx0..=tx1 {
                let Some((src_arc, _)) =
                    mip_cache.get_surface_tile_readonly(surf, lod, TileCoord::new(tx, ty))
                else {
                    continue;
                };
                let src_data = src_arc.as_slice();
                let tile_cx0 = i64::from(tx) * CPU_TILE_SIZE_I64 + off_x;
                let sub_cx0 = ix0.max(tile_cx0);
                let sub_cx1 = ix1.min(tile_cx0 + CPU_TILE_SIZE_I64);
                let count = (sub_cx1 - sub_cx0) as usize;
                let src_col0 = (sub_cx0 - tile_cx0) as usize;
                let dst_col0 = (sub_cx0 - rect_x0) as usize;

                for cy in sub_cy0..sub_cy1 {
                    let src_row = (cy - tile_cy0) as usize;
                    let src_start = (src_row * tile_side + src_col0) * 4;
                    let dst_start = ((cy - rect_y0) as usize) * stride + dst_col0 * 4;
                    let src_chunks = src_data[src_start..src_start + count * 4]
                        .as_chunks::<4>()
                        .0;
                    let dst_chunks = out_rgba[dst_start..dst_start + count * 4]
                        .as_chunks_mut::<4>()
                        .0;

                    for (i, (dst, &src)) in dst_chunks.iter_mut().zip(src_chunks.iter()).enumerate()
                    {
                        if src[3] == 0 {
                            continue;
                        }
                        let cx = sub_cx0 + i as i64;
                        let mask_a = match &mut mask_reader {
                            Some(mr) => mr.get_alpha(cx - mask_off_x, cy - mask_off_y),
                            None => 255,
                        };
                        if mask_a == 0 {
                            continue;
                        }
                        let clip_a = match &mut clip_reader {
                            Some(cr) => cr.get_alpha(cx, cy),
                            None => 255,
                        };
                        if clip_a == 0 {
                            continue;
                        }
                        let sa = (f32::from(src[3]) * op_scale)
                            * (f32::from(mask_a) * INV_255)
                            * (f32::from(clip_a) * INV_255);
                        if sa <= 1e-5 {
                            continue;
                        }
                        if mode == BlendMode::Normal {
                            if dst[3] == 0 {
                                *dst = [
                                    src[0],
                                    src[1],
                                    src[2],
                                    (sa * 255.0).round().clamp(0.0, 255.0) as u8,
                                ];
                            } else if sa >= 1.0 - 1e-5 {
                                *dst = [src[0], src[1], src[2], 255];
                            } else {
                                blend_normal_straight_fast(dst, src, sa);
                            }
                        } else {
                            blend_mode_straight_fast(dst, src, sa, mode);
                        }
                    }
                }
            }
        }
    }
}

/// Initializes `out_rgba` with `canvas_bg` and composites `layers` at `lod`.
#[allow(clippy::too_many_arguments)]
pub fn composite_rect_layers_lod(
    layers: &[Layer],
    canvas_bg: Option<[u8; 3]>,
    lod: u8,
    x0_lod: i32,
    y0_lod: i32,
    w_lod: u32,
    h_lod: u32,
    mip_cache: &TileMipCache,
    out_rgba: &mut [u8],
) {
    let expected = (w_lod as usize) * (h_lod as usize) * 4;
    if w_lod == 0 || h_lod == 0 || out_rgba.len() < expected {
        return;
    }
    match canvas_bg {
        Some([r, g, b]) => {
            for px in out_rgba[..expected].as_chunks_mut::<4>().0 {
                *px = [r, g, b, 255];
            }
        }
        None => {
            out_rgba[..expected].fill(0);
        }
    }
    composite_layers_range_lod_onto(
        layers,
        0..layers.len(),
        lod,
        x0_lod,
        y0_lod,
        w_lod,
        h_lod,
        mip_cache,
        out_rgba,
    );
}
