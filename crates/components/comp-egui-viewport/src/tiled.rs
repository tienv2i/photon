//! Reusable `512 × 512` `Glow`-optimized GPU Tile Pool & Multi-Resolution LOD Renderer (`L2`).
//!
//! Designed for both `photon-image-viewer` and future `photon-image-editor` working directly on
//! `egui::Context` / `egui::Painter`:
//! - Base Overview (`<= 2048 px`) drawn underneath with hardware bilinear mipmaps (`0` black holes)
//! - Optimal LOD level selection based on `effective_scale * pixels_per_point`
//! - Uniform `[512, 512]` GPU tiles (`510 × 510` content + `1 px` guard border) sampled via
//!   exact inner UV `[1/512 .. (1 + content)/512]` -> **0 seams** across fractional zoom/DPI
//! - Evicted slots reuse existing `TextureHandle`s via `TextureHandle::set_partial([0, 0], ...)`
//!   (`glTexSubImage2D`), eliminating `glGenTextures` / `glDeleteTextures` churn
//! - Center-out visibility ordering + 1-tile perimeter prefetch, capped at `<= 4` uploads/frame.

use std::collections::{HashMap, HashSet, VecDeque};

use egui::{
    Color32, ColorImage, Context, Painter, Pos2, Rect, TextureFilter, TextureHandle,
    TextureOptions, TextureWrapMode,
};

pub const VIEWPORT_TILE_SIZE_PX: u32 = 512;
pub const VIEWPORT_TILE_GUARD_PX: u32 = 1;
pub const VIEWPORT_TILE_CONTENT_PX: u32 = VIEWPORT_TILE_SIZE_PX - 2 * VIEWPORT_TILE_GUARD_PX;
pub const MAX_TILE_UPLOADS_PER_FRAME: usize = 4;

pub const TILE_TEXTURE_OPTIONS: TextureOptions = TextureOptions {
    magnification: TextureFilter::Linear,
    minification: TextureFilter::Linear,
    wrap_mode: TextureWrapMode::ClampToEdge,
    mipmap_mode: None, // LOD pyramid levels already serve as hardware-free tile mipmaps
};

pub const TILE_TEXTURE_OPTIONS_NEAREST: TextureOptions = TextureOptions {
    magnification: TextureFilter::Nearest,
    minification: TextureFilter::Linear,
    wrap_mode: TextureWrapMode::ClampToEdge,
    mipmap_mode: None,
};

/// Select magnification filter for tile textures: `Nearest` at `>= 4.0x` physical pixel zoom
/// for razor-sharp pixel inspection, `Linear` below `4.0x`.
#[inline]
pub fn tile_texture_options_for_scale(effective_pixel_scale: f32) -> TextureOptions {
    if effective_pixel_scale >= 4.0 {
        TILE_TEXTURE_OPTIONS_NEAREST
    } else {
        TILE_TEXTURE_OPTIONS
    }
}

pub const OVERVIEW_TEXTURE_OPTIONS: TextureOptions = TextureOptions {
    magnification: TextureFilter::Linear,
    minification: TextureFilter::Linear,
    wrap_mode: TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(TextureFilter::Linear), // glGenerateMipmap + GL_LINEAR_MIPMAP_LINEAR in egui_glow
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub generation: u64,
    pub level: u8,
    pub tile_x: u32,
    pub tile_y: u32,
}

pub struct PaddedTileUpload {
    pub content_width: u32,
    pub content_height: u32,
    pub image: ColorImage,
}

struct CachedGpuTile {
    texture: TextureHandle,
    content_width: u32,
    content_height: u32,
    magnification: TextureFilter,
    stale: bool,
    last_used_tick: u64,
}

/// Draw context for [`TiledViewportPool::paint_mutable_tiled_canvas`] (non-destructive editor canvas).
///
/// Unlike [`TiledPaintCtx`], this renderer NEVER paints the overview texture behind resident
/// detailed tiles, eliminating alpha double-compositing on semi-transparent documents.
pub struct MutableTiledPaintCtx<'a> {
    pub painter: &'a Painter,
    pub canvas_rect: Rect,
    pub image_rect: Rect,
    pub structural_generation: u64,
    pub level_dims: &'a [[u32; 2]],
    pub effective_pixel_scale: f32,
}

/// Telemetry & missing-tile schedule returned by [`TiledViewportPool::paint_mutable_tiled_canvas`].
#[derive(Debug, Clone, Default)]
pub struct MutableTiledRenderReport {
    pub active_lod: u8,
    pub visible_tiles_needed: usize,
    pub visible_tiles_ready: usize,
    pub gpu_cache_hits: u64,
    pub gpu_cache_misses: u64,
    /// Visible GPU tile coordinates `(tx, ty)` at `active_lod` ordered center-out that are not
    /// currently resident in the GPU pool.
    pub missing_visible_tiles: Vec<(u32, u32)>,
    /// 1-tile perimeter prefetch ring `(tx, ty)` at `active_lod` ordered center-out that are not
    /// currently resident in the GPU pool.
    pub missing_prefetch_tiles: Vec<(u32, u32)>,
    /// Resident visible tiles whose `magnification` filter does not match the desired filter for
    /// `effective_pixel_scale` (e.g. crossing the `4.0x` Nearest/Linear threshold).
    pub filter_mismatch_tiles: Vec<(u32, u32)>,
    /// Resident visible tiles that were marked stale by an edit; still painted on screen to prevent
    /// blank/blurry flashes, and scheduled for in-place recomposite + `glTexSubImage2D` replacement.
    pub stale_visible_tiles: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TiledRenderReport {
    pub active_lod: u8,
    pub visible_tiles_needed: usize,
    pub visible_tiles_ready: usize,
    pub tiles_cached_gpu: usize,
    pub tiles_gpu_budget_bytes: usize,
    pub tiles_uploaded_total: u64,
    pub tiles_evicted_total: u64,
    pub gl_sub_image_reuses: u64,
    pub pending_more_tiles: bool,
}

/// Draw context for [`TiledViewportPool::paint_tiled_image`].
pub struct TiledPaintCtx<'a> {
    pub ctx: &'a Context,
    pub painter: &'a Painter,
    pub canvas_rect: Rect,
    pub image_rect: Rect,
    pub backdrop: Color32,
    pub generation: u64,
    pub full_size: [u32; 2],
    pub overview_size: [u32; 2],
    pub overview_rgba8: &'a [u8],
    pub level_dims: &'a [[u32; 2]],
    pub effective_pixel_scale: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub rotation_quarters: u8,
    pub defer_tile_uploads: bool,
}

/// Bounded LRU GPU Tile Pool with Base Overview + `glTexSubImage2D` texture handle recycling.
pub struct TiledViewportPool {
    overview: Option<(u64, TextureHandle)>,
    tiles: HashMap<TileKey, CachedGpuTile>,
    lru_order: VecDeque<(TileKey, u64)>,
    lru_tick: u64,
    recycled_handles: Vec<TextureHandle>,
    max_slots: usize,
    budget_bytes: usize,
    last_generation: u64,
    tiles_uploaded_total: u64,
    tiles_evicted_total: u64,
    gl_sub_image_reuses: u64,
    slot_seq: u64,
}

impl TiledViewportPool {
    pub fn new(gpu_tile_budget_bytes: usize) -> Self {
        let tile_bytes = (VIEWPORT_TILE_SIZE_PX as usize) * (VIEWPORT_TILE_SIZE_PX as usize) * 4;
        let max_slots = (gpu_tile_budget_bytes / tile_bytes).clamp(8, 256);
        Self {
            overview: None,
            tiles: HashMap::new(),
            lru_order: VecDeque::new(),
            lru_tick: 0,
            recycled_handles: Vec::new(),
            max_slots,
            budget_bytes: max_slots * tile_bytes,
            last_generation: 0,
            tiles_uploaded_total: 0,
            tiles_evicted_total: 0,
            gl_sub_image_reuses: 0,
            slot_seq: 0,
        }
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    pub fn cached_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn has_overview_generation(&self, generation: u64) -> bool {
        matches!(&self.overview, Some((g, _)) if *g == generation)
    }

    pub fn tiles_uploaded_total(&self) -> u64 {
        self.tiles_uploaded_total
    }

    pub fn gl_sub_image_reuses(&self) -> u64 {
        self.gl_sub_image_reuses
    }

    pub fn clear(&mut self) {
        self.overview = None;
        self.tiles.clear();
        self.lru_order.clear();
        self.recycled_handles.clear();
        self.last_generation = 0;
    }

    /// Explicit reset when closing or switching documents; recycles GPU tile handles so the next
    /// document reuses existing VRAM textures via `glTexSubImage2D`.
    pub fn clear_document(&mut self) {
        self.overview = None;
        let old_tiles = std::mem::take(&mut self.tiles);
        self.lru_order.clear();
        for (_, v) in old_tiles {
            if self.recycled_handles.len() < self.max_slots {
                self.recycled_handles.push(v.texture);
            }
        }
        self.last_generation = 0;
    }

    /// Ensure the pool matches `structural_generation` (changes only on doc switch or canvas resize).
    pub fn ensure_generation(&mut self, structural_generation: u64) {
        if self.last_generation != structural_generation {
            let old_tiles = std::mem::take(&mut self.tiles);
            self.lru_order.clear();
            for (_, v) in old_tiles {
                if self.recycled_handles.len() < self.max_slots {
                    self.recycled_handles.push(v.texture);
                }
            }
            if !matches!(&self.overview, Some((g, _)) if *g == structural_generation) {
                self.overview = None;
            }
            self.last_generation = structural_generation;
        }
    }

    /// Estimated GPU memory currently resident in `tiles` (512×512×4 per tile) + overview texture.
    pub fn estimated_gpu_bytes(&self) -> u64 {
        let tile_bytes = (VIEWPORT_TILE_SIZE_PX as u64) * (VIEWPORT_TILE_SIZE_PX as u64) * 4;
        let mut total = (self.tiles.len() as u64) * tile_bytes;
        if let Some((_, ov)) = &self.overview {
            let sz = ov.size();
            total += (sz[0] as u64) * (sz[1] as u64) * 4;
        }
        total
    }

    pub fn has_tile(&self, key: &TileKey) -> bool {
        self.tiles.contains_key(key)
    }

    pub fn tile_filter(&self, key: &TileKey) -> Option<TextureFilter> {
        self.tiles.get(key).map(|t| t.magnification)
    }

    /// Evict a single GPU tile and push its `TextureHandle` to `recycled_handles` for reuse.
    pub fn invalidate_tile(&mut self, key: TileKey) -> bool {
        if let Some(removed) = self.tiles.remove(&key) {
            if self.recycled_handles.len() < self.max_slots {
                self.recycled_handles.push(removed.texture);
            }
            self.tiles_evicted_total += 1;
            self.maybe_compact_lru();
            true
        } else {
            false
        }
    }

    /// Mark intersecting GPU tiles as `stale` WITHOUT evicting them so the canvas keeps showing
    /// the previous tile content until the recomposited replacement arrives (0 flash / 0 blurry
    /// fallback to overview during live edits). Returns the number of tiles marked stale.
    pub fn mark_canvas_rect_stale(
        &mut self,
        structural_generation: u64,
        rect_px: [u32; 4],
        level_dims: &[[u32; 2]],
    ) -> usize {
        let [rx0, ry0, rx1, ry1] = rect_px;
        if rx0 >= rx1 || ry0 >= ry1 {
            return 0;
        }
        let max_w = level_dims.first().map(|d| d[0]).unwrap_or(u32::MAX);
        let max_h = level_dims.first().map(|d| d[1]).unwrap_or(u32::MAX);
        let mut marked = 0usize;
        for (k, tile) in &mut self.tiles {
            if k.generation != structural_generation {
                continue;
            }
            let scale = 1u32.checked_shl(u32::from(k.level)).unwrap_or(u32::MAX);
            let tx0 = k
                .tile_x
                .saturating_mul(VIEWPORT_TILE_CONTENT_PX)
                .saturating_mul(scale);
            let ty0 = k
                .tile_y
                .saturating_mul(VIEWPORT_TILE_CONTENT_PX)
                .saturating_mul(scale);
            let pad = scale;
            let gx0 = tx0.saturating_sub(pad);
            let gy0 = ty0.saturating_sub(pad);
            let tile_span = VIEWPORT_TILE_CONTENT_PX.saturating_mul(scale);
            let gx1 = tx0.saturating_add(tile_span).saturating_add(pad).min(max_w);
            let gy1 = ty0.saturating_add(tile_span).saturating_add(pad).min(max_h);
            if gx0 < rx1 && gx1 > rx0 && gy0 < ry1 && gy1 > ry0 {
                tile.stale = true;
                marked += 1;
            }
        }
        marked
    }

    pub fn is_tile_stale(&self, key: &TileKey) -> bool {
        self.tiles.get(key).is_some_and(|t| t.stale)
    }

    /// Evict only GPU tiles belonging to `structural_generation` across all LOD levels whose canvas
    /// coverage intersects `rect_px = [x0, y0, x1, y1]` (in full-resolution canvas pixels).
    /// Returns the number of evicted tiles.
    pub fn invalidate_canvas_rect(
        &mut self,
        structural_generation: u64,
        rect_px: [u32; 4],
        level_dims: &[[u32; 2]],
    ) -> usize {
        let [rx0, ry0, rx1, ry1] = rect_px;
        if rx0 >= rx1 || ry0 >= ry1 {
            return 0;
        }
        let to_evict: Vec<TileKey> = self
            .tiles
            .keys()
            .copied()
            .filter(|k| {
                if k.generation != structural_generation {
                    return false;
                }
                let scale = 1u32.checked_shl(u32::from(k.level)).unwrap_or(u32::MAX);
                let tx0 = k
                    .tile_x
                    .saturating_mul(VIEWPORT_TILE_CONTENT_PX)
                    .saturating_mul(scale);
                let ty0 = k
                    .tile_y
                    .saturating_mul(VIEWPORT_TILE_CONTENT_PX)
                    .saturating_mul(scale);
                // Include 1-pixel guard border margin in canvas space so neighbor tiles sharing
                // the guard edge are also refreshed cleanly.
                let pad = scale;
                let gx0 = tx0.saturating_sub(pad);
                let gy0 = ty0.saturating_sub(pad);
                let tile_span = VIEWPORT_TILE_CONTENT_PX.saturating_mul(scale);
                let max_w = level_dims.first().map(|d| d[0]).unwrap_or(u32::MAX);
                let max_h = level_dims.first().map(|d| d[1]).unwrap_or(u32::MAX);
                let gx1 = tx0.saturating_add(tile_span).saturating_add(pad).min(max_w);
                let gy1 = ty0.saturating_add(tile_span).saturating_add(pad).min(max_h);
                gx0 < rx1 && gx1 > rx0 && gy0 < ry1 && gy1 > ry0
            })
            .collect();

        let mut evicted = 0usize;
        for key in to_evict {
            if self.invalidate_tile(key) {
                evicted += 1;
            }
        }
        evicted
    }

    /// Upload or replace the base overview texture for `structural_generation`.
    pub fn upload_overview(
        &mut self,
        ctx: &Context,
        structural_generation: u64,
        size: [u32; 2],
        rgba8: &[u8],
    ) {
        self.ensure_generation(structural_generation);
        let color_img =
            ColorImage::from_rgba_unmultiplied([size[0] as usize, size[1] as usize], rgba8);
        if let Some((g, handle)) = self.overview.as_mut()
            && *g == structural_generation
            && handle.size() == [size[0] as usize, size[1] as usize]
        {
            handle.set_partial([0, 0], color_img, OVERVIEW_TEXTURE_OPTIONS);
            self.gl_sub_image_reuses += 1;
            return;
        }
        let handle = ctx.load_texture(
            format!("photon-overview-{structural_generation}"),
            color_img,
            OVERVIEW_TEXTURE_OPTIONS,
        );
        self.overview = Some((structural_generation, handle));
    }

    /// Partially update a sub-rectangle of an existing overview texture via `TextureHandle::set_partial`.
    /// Returns `false` if no matching overview texture is currently resident.
    pub fn update_overview_partial(
        &mut self,
        structural_generation: u64,
        pos: [usize; 2],
        size: [u32; 2],
        rgba8: &[u8],
    ) -> bool {
        if let Some((g, handle)) = self.overview.as_mut()
            && *g == structural_generation
        {
            let ov_sz = handle.size();
            if pos[0] + (size[0] as usize) <= ov_sz[0] && pos[1] + (size[1] as usize) <= ov_sz[1] {
                let sub =
                    ColorImage::from_rgba_unmultiplied([size[0] as usize, size[1] as usize], rgba8);
                handle.set_partial(pos, sub, OVERVIEW_TEXTURE_OPTIONS);
                self.gl_sub_image_reuses += 1;
                return true;
            }
        }
        false
    }

    /// Upload or update a single mutable GPU tile with explicit `TextureOptions` (`Linear` or `Nearest`).
    /// Reuses the existing `TextureHandle` for `key` if already resident, or pops from `recycled_handles`.
    pub fn upload_tile_with_options(
        &mut self,
        ctx: &Context,
        key: TileKey,
        upload: PaddedTileUpload,
        options: TextureOptions,
    ) {
        self.upload_tile_with_options_and_stale(ctx, key, upload, options, false);
    }

    /// Same as [`Self::upload_tile_with_options`], but lets the caller keep `stale = true` when
    /// uploading an intermediate revision during continuous interactive drags so the latest revision
    /// is still scheduled cleanly without reverting to stale older content.
    pub fn upload_tile_with_options_and_stale(
        &mut self,
        ctx: &Context,
        key: TileKey,
        upload: PaddedTileUpload,
        options: TextureOptions,
        keep_stale: bool,
    ) {
        self.ensure_generation(key.generation);
        if let Some(existing) = self.tiles.get_mut(&key) {
            existing.texture.set_partial([0, 0], upload.image, options);
            existing.content_width = upload.content_width;
            existing.content_height = upload.content_height;
            existing.magnification = options.magnification;
            existing.stale = keep_stale;
            self.gl_sub_image_reuses += 1;
            self.tiles_uploaded_total += 1;
            self.touch_lru(key);
            return;
        }

        let mut reuse_handle = self.recycled_handles.pop();
        if reuse_handle.is_none() && self.tiles.len() >= self.max_slots {
            reuse_handle = self.evict_one_for_reuse();
        }

        let texture = if let Some(mut handle) = reuse_handle {
            handle.set_partial([0, 0], upload.image, options);
            self.gl_sub_image_reuses += 1;
            handle
        } else {
            self.slot_seq += 1;
            let name = format!("photon-tile-slot-{}", self.slot_seq);
            ctx.load_texture(name, upload.image, options)
        };

        self.lru_tick = self.lru_tick.wrapping_add(1);
        let tick = self.lru_tick;
        self.tiles.insert(
            key,
            CachedGpuTile {
                texture,
                content_width: upload.content_width,
                content_height: upload.content_height,
                magnification: options.magnification,
                stale: keep_stale,
                last_used_tick: tick,
            },
        );
        self.lru_order.push_back((key, tick));
        self.maybe_compact_lru();
        self.tiles_uploaded_total += 1;
    }

    fn touch_lru(&mut self, key: TileKey) {
        if let Some(tile) = self.tiles.get_mut(&key) {
            self.lru_tick = self.lru_tick.wrapping_add(1);
            tile.last_used_tick = self.lru_tick;
            self.lru_order.push_back((key, self.lru_tick));
            self.maybe_compact_lru();
        }
    }

    fn maybe_compact_lru(&mut self) {
        let cap = (self.max_slots * 4).max(128);
        if self.lru_order.len() > cap {
            let tiles = &self.tiles;
            self.lru_order
                .retain(|(k, ts)| tiles.get(k).is_some_and(|t| t.last_used_tick == *ts));
        }
    }

    fn evict_one_for_reuse(&mut self) -> Option<TextureHandle> {
        while let Some((oldest, ts)) = self.lru_order.pop_front() {
            if self
                .tiles
                .get(&oldest)
                .is_some_and(|t| t.last_used_tick == ts)
                && let Some(removed) = self.tiles.remove(&oldest)
            {
                self.tiles_evicted_total += 1;
                return Some(removed.texture);
            }
        }
        None
    }

    fn upload_or_reuse_tile(&mut self, ctx: &Context, key: TileKey, upload: PaddedTileUpload) {
        let mut reuse_handle = self.recycled_handles.pop();
        if reuse_handle.is_none() && self.tiles.len() >= self.max_slots {
            reuse_handle = self.evict_one_for_reuse();
        }

        let texture = if let Some(mut handle) = reuse_handle {
            handle.set_partial([0, 0], upload.image, TILE_TEXTURE_OPTIONS);
            self.gl_sub_image_reuses += 1;
            handle
        } else {
            self.slot_seq += 1;
            let name = format!("photon-tile-slot-{}", self.slot_seq);
            ctx.load_texture(name, upload.image, TILE_TEXTURE_OPTIONS)
        };

        self.lru_tick = self.lru_tick.wrapping_add(1);
        let tick = self.lru_tick;
        self.tiles.insert(
            key,
            CachedGpuTile {
                texture,
                content_width: upload.content_width,
                content_height: upload.content_height,
                magnification: TILE_TEXTURE_OPTIONS.magnification,
                stale: false,
                last_used_tick: tick,
            },
        );
        self.lru_order.push_back((key, tick));
        self.maybe_compact_lru();
        self.tiles_uploaded_total += 1;
    }

    /// Select ideal pyramid LOD index (`0` = 1:1 full res, `1` = 1:2, ...) from physical pixel scale.
    pub fn choose_lod(effective_pixel_scale: f32, level_count: usize) -> u8 {
        if level_count <= 1 || !effective_pixel_scale.is_finite() || effective_pixel_scale <= 0.0 {
            return 0;
        }
        let max_lod = (level_count - 1) as u8;
        if effective_pixel_scale >= 1.0 {
            return 0;
        }
        let raw_lod = (1.0 / effective_pixel_scale).log2().floor().max(0.0);
        (raw_lod as u32).min(u32::from(max_lod)) as u8
    }

    /// Render Base Overview + visible high-resolution `512×512` LOD tiles, returning telemetry.
    pub fn paint_tiled_image(
        &mut self,
        paint: TiledPaintCtx<'_>,
        mut slice_tile: impl FnMut(u8, u32, u32) -> Option<PaddedTileUpload>,
    ) -> TiledRenderReport {
        if self.last_generation != paint.generation {
            // Recycle existing 512x512 GPU textures immediately into `recycled_handles` so changing
            // images reuses VRAM slots via `glTexSubImage2D` (`0` glGenTextures)!
            let old_tiles = std::mem::take(&mut self.tiles);
            self.lru_order.clear();
            for (_, v) in old_tiles {
                if self.recycled_handles.len() < self.max_slots {
                    self.recycled_handles.push(v.texture);
                }
            }
            self.last_generation = paint.generation;
        }

        paint
            .painter
            .rect_filled(paint.canvas_rect, 0.0, paint.backdrop);

        // 1. Always paint Base Overview underneath so panning/zooming never shows blank areas
        let need_ov = !matches!(&self.overview, Some((g, _)) if *g == paint.generation);
        if need_ov {
            let color_img = ColorImage::from_rgba_unmultiplied(
                [
                    paint.overview_size[0] as usize,
                    paint.overview_size[1] as usize,
                ],
                paint.overview_rgba8,
            );
            let handle = paint.ctx.load_texture(
                format!("photon-overview-{}", paint.generation),
                color_img,
                OVERVIEW_TEXTURE_OPTIONS,
            );
            self.overview = Some((paint.generation, handle));
        }

        let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let q = paint.rotation_quarters % 4;
        if let Some((_, ov_tex)) = &self.overview {
            crate::paint_transformed_texture_rect(
                paint.painter,
                paint.canvas_rect,
                ov_tex.id(),
                paint.image_rect,
                full_uv,
                paint.flip_h,
                paint.flip_v,
                q,
            );
        }

        if paint.level_dims.is_empty() {
            return TiledRenderReport {
                active_lod: 0,
                tiles_cached_gpu: self.tiles.len(),
                tiles_gpu_budget_bytes: self.budget_bytes,
                tiles_uploaded_total: self.tiles_uploaded_total,
                tiles_evicted_total: self.tiles_evicted_total,
                gl_sub_image_reuses: self.gl_sub_image_reuses,
                ..Default::default()
            };
        }

        // Compute active LOD; if active LOD is already the overview level (`level_dims.len() - 1`),
        // 1 overview draw call suffices with zero extra tile slicing!
        let active_lod = Self::choose_lod(paint.effective_pixel_scale, paint.level_dims.len());
        let overview_lod = (paint.level_dims.len() - 1) as u8;
        if active_lod == overview_lod && paint.level_dims.len() > 1 {
            return TiledRenderReport {
                active_lod,
                tiles_cached_gpu: self.tiles.len(),
                tiles_gpu_budget_bytes: self.budget_bytes,
                tiles_uploaded_total: self.tiles_uploaded_total,
                tiles_evicted_total: self.tiles_evicted_total,
                gl_sub_image_reuses: self.gl_sub_image_reuses,
                ..Default::default()
            };
        }

        let lvl_dim = paint.level_dims[usize::from(active_lod)];
        let lvl_w = lvl_dim[0].max(1) as f32;
        let lvl_h = lvl_dim[1].max(1) as f32;

        let visible = paint.image_rect.intersect(paint.canvas_rect);
        if visible.width() <= 0.0 || visible.height() <= 0.0 {
            return TiledRenderReport {
                active_lod,
                tiles_cached_gpu: self.tiles.len(),
                tiles_gpu_budget_bytes: self.budget_bytes,
                tiles_uploaded_total: self.tiles_uploaded_total,
                tiles_evicted_total: self.tiles_evicted_total,
                gl_sub_image_reuses: self.gl_sub_image_reuses,
                ..Default::default()
            };
        }

        let vis_min_x = ((visible.left() - paint.image_rect.left())
            / paint.image_rect.width().max(1.0))
        .clamp(0.0, 1.0);
        let vis_max_x = ((visible.right() - paint.image_rect.left())
            / paint.image_rect.width().max(1.0))
        .clamp(0.0, 1.0);
        let vis_min_y = ((visible.top() - paint.image_rect.top())
            / paint.image_rect.height().max(1.0))
        .clamp(0.0, 1.0);
        let vis_max_y = ((visible.bottom() - paint.image_rect.top())
            / paint.image_rect.height().max(1.0))
        .clamp(0.0, 1.0);

        // Map visual `[vis_min_x..vis_max_x, vis_min_y..vis_max_y]` back to unrotated/unflipped source `[0..1]^2`.
        let (mut rel_min_x, mut rel_max_x, mut rel_min_y, mut rel_max_y) = match q {
            1 => (vis_min_y, vis_max_y, 1.0 - vis_max_x, 1.0 - vis_min_x),
            2 => (
                1.0 - vis_max_x,
                1.0 - vis_min_x,
                1.0 - vis_max_y,
                1.0 - vis_min_y,
            ),
            3 => (1.0 - vis_max_y, 1.0 - vis_min_y, vis_min_x, vis_max_x),
            _ => (vis_min_x, vis_max_x, vis_min_y, vis_max_y),
        };
        if paint.flip_h {
            (rel_min_x, rel_max_x) = (1.0 - rel_max_x, 1.0 - rel_min_x);
        }
        if paint.flip_v {
            (rel_min_y, rel_max_y) = (1.0 - rel_max_y, 1.0 - rel_min_y);
        }

        let max_tx = lvl_dim[0].saturating_sub(1) / VIEWPORT_TILE_CONTENT_PX;
        let max_ty = lvl_dim[1].saturating_sub(1) / VIEWPORT_TILE_CONTENT_PX;

        let min_tx = ((rel_min_x * lvl_w).floor() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_tx);
        let max_vis_tx = ((rel_max_x * lvl_w).ceil() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_tx);
        let min_ty = ((rel_min_y * lvl_h).floor() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_ty);
        let max_vis_ty = ((rel_max_y * lvl_h).ceil() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_ty);

        let center_x = 0.5 * (f32::from(min_tx as u16) + f32::from(max_vis_tx as u16));
        let center_y = 0.5 * (f32::from(min_ty as u16) + f32::from(max_vis_ty as u16));

        let mut visible_keys = Vec::new();
        for ty in min_ty..=max_vis_ty {
            for tx in min_tx..=max_vis_tx {
                let dist = (tx as f32 - center_x).hypot(ty as f32 - center_y);
                visible_keys.push((dist, tx, ty));
            }
        }
        visible_keys.sort_by(|a, b| a.0.total_cmp(&b.0));

        // 1-tile perimeter prefetch ring beyond viewport edges
        let mut ring_keys = Vec::new();
        let pf_min_tx = min_tx.saturating_sub(1);
        let pf_max_tx = (max_vis_tx + 1).min(max_tx);
        let pf_min_ty = min_ty.saturating_sub(1);
        let pf_max_ty = (max_vis_ty + 1).min(max_ty);
        let mut seen_vis: HashSet<(u32, u32)> =
            visible_keys.iter().map(|(_, tx, ty)| (*tx, *ty)).collect();
        for ty in pf_min_ty..=pf_max_ty {
            for tx in pf_min_tx..=pf_max_tx {
                if !seen_vis.contains(&(tx, ty)) {
                    let dist = (tx as f32 - center_x).hypot(ty as f32 - center_y);
                    ring_keys.push((dist, tx, ty));
                    seen_vis.insert((tx, ty));
                }
            }
        }
        ring_keys.sort_by(|a, b| a.0.total_cmp(&b.0));

        // Upload up to MAX_TILE_UPLOADS_PER_FRAME missing visible tiles first, then prefetch ring
        // (skipped while actively resizing so dragging window borders stays locked at display FPS).
        let upload_budget = if paint.defer_tile_uploads {
            0
        } else {
            MAX_TILE_UPLOADS_PER_FRAME
        };
        let mut uploads = 0usize;
        let mut missing_visible = false;
        for &(_, tx, ty) in visible_keys.iter().chain(ring_keys.iter()) {
            let is_vis = tx >= min_tx && tx <= max_vis_tx && ty >= min_ty && ty <= max_vis_ty;
            let key = TileKey {
                generation: paint.generation,
                level: active_lod,
                tile_x: tx,
                tile_y: ty,
            };
            if self.tiles.contains_key(&key) {
                self.touch_lru(key);
                continue;
            }
            if uploads >= upload_budget {
                if is_vis {
                    missing_visible = true;
                }
                continue;
            }
            if let Some(slice) = slice_tile(active_lod, tx, ty) {
                self.upload_or_reuse_tile(paint.ctx, key, slice);
                uploads += 1;
            }
        }

        // Paint ready visible tiles with exact guard-border UV `[1/512 .. (1 + content)/512]`
        let tile_side_f = VIEWPORT_TILE_SIZE_PX as f32;
        let guard_f = VIEWPORT_TILE_GUARD_PX as f32;
        let mut ready_count = 0usize;
        for &(_, tx, ty) in &visible_keys {
            let key = TileKey {
                generation: paint.generation,
                level: active_lod,
                tile_x: tx,
                tile_y: ty,
            };
            let Some(tile) = self.tiles.get(&key) else {
                continue;
            };
            ready_count += 1;
            let x0_lvl = (tx * VIEWPORT_TILE_CONTENT_PX) as f32;
            let y0_lvl = (ty * VIEWPORT_TILE_CONTENT_PX) as f32;
            let x1_lvl = x0_lvl + (tile.content_width as f32);
            let y1_lvl = y0_lvl + (tile.content_height as f32);

            let mut sx0 = (x0_lvl / lvl_w).clamp(0.0, 1.0);
            let mut sx1 = (x1_lvl / lvl_w).clamp(0.0, 1.0);
            let mut sy0 = (y0_lvl / lvl_h).clamp(0.0, 1.0);
            let mut sy1 = (y1_lvl / lvl_h).clamp(0.0, 1.0);
            if paint.flip_h {
                (sx0, sx1) = (1.0 - sx1, 1.0 - sx0);
            }
            if paint.flip_v {
                (sy0, sy1) = (1.0 - sy1, 1.0 - sy0);
            }
            let (vx0, vx1, vy0, vy1) = match q {
                1 => (1.0 - sy1, 1.0 - sy0, sx0, sx1),
                2 => (1.0 - sx1, 1.0 - sx0, 1.0 - sy1, 1.0 - sy0),
                3 => (sy0, sy1, 1.0 - sx1, 1.0 - sx0),
                _ => (sx0, sx1, sy0, sy1),
            };

            let dst = Rect::from_min_max(
                Pos2::new(
                    paint.image_rect.left() + vx0 * paint.image_rect.width(),
                    paint.image_rect.top() + vy0 * paint.image_rect.height(),
                ),
                Pos2::new(
                    paint.image_rect.left() + vx1 * paint.image_rect.width(),
                    paint.image_rect.top() + vy1 * paint.image_rect.height(),
                ),
            );
            let uv = Rect::from_min_max(
                Pos2::new(guard_f / tile_side_f, guard_f / tile_side_f),
                Pos2::new(
                    (guard_f + tile.content_width as f32) / tile_side_f,
                    (guard_f + tile.content_height as f32) / tile_side_f,
                ),
            );
            crate::paint_transformed_texture_rect(
                paint.painter,
                paint.canvas_rect,
                tile.texture.id(),
                dst,
                uv,
                paint.flip_h,
                paint.flip_v,
                q,
            );
        }

        if missing_visible && !paint.defer_tile_uploads {
            paint.ctx.request_repaint();
        }

        TiledRenderReport {
            active_lod,
            visible_tiles_needed: visible_keys.len(),
            visible_tiles_ready: ready_count,
            tiles_cached_gpu: self.tiles.len(),
            tiles_gpu_budget_bytes: self.budget_bytes,
            tiles_uploaded_total: self.tiles_uploaded_total,
            tiles_evicted_total: self.tiles_evicted_total,
            gl_sub_image_reuses: self.gl_sub_image_reuses,
            pending_more_tiles: missing_visible,
        }
    }

    /// Paint a mutable tiled canvas (non-destructive editor) with **zero alpha double-compositing**:
    /// - For each visible GPU tile slot `(tx, ty)` at `active_lod`:
    ///   - If the detailed tile is resident in `self.tiles`: paint ONLY that tile (never overview underneath).
    ///   - If the detailed tile is missing/pending: paint ONLY the clipped sub-UV of `self.overview`
    ///     inside that missing tile's rect as a temporary placeholder.
    /// - Returns center-out lists of missing visible tiles and 1-tile perimeter prefetch tiles so
    ///   the caller's background compositor worker can compute them asynchronously.
    pub fn paint_mutable_tiled_canvas(
        &mut self,
        paint: MutableTiledPaintCtx<'_>,
    ) -> MutableTiledRenderReport {
        self.ensure_generation(paint.structural_generation);

        if paint.level_dims.is_empty() {
            return MutableTiledRenderReport::default();
        }

        let active_lod = Self::choose_lod(paint.effective_pixel_scale, paint.level_dims.len());
        let overview_lod = (paint.level_dims.len() - 1) as u8;
        let desired_filter =
            tile_texture_options_for_scale(paint.effective_pixel_scale).magnification;

        // Zoomed way out: overview texture alone covers the canvas cleanly with 1 draw call and
        // zero overlapping detailed tiles (no double-compositing).
        if active_lod == overview_lod && paint.level_dims.len() > 1 {
            if let Some((g, ov_tex)) = &self.overview
                && *g == paint.structural_generation
            {
                let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                crate::paint_transformed_texture_rect(
                    paint.painter,
                    paint.canvas_rect,
                    ov_tex.id(),
                    paint.image_rect,
                    full_uv,
                    false,
                    false,
                    0,
                );
            }
            return MutableTiledRenderReport {
                active_lod,
                ..Default::default()
            };
        }

        let lvl_dim = paint.level_dims[usize::from(active_lod)];
        let lvl_w = lvl_dim[0].max(1) as f32;
        let lvl_h = lvl_dim[1].max(1) as f32;

        let visible = paint.image_rect.intersect(paint.canvas_rect);
        if visible.width() <= 0.0 || visible.height() <= 0.0 {
            return MutableTiledRenderReport {
                active_lod,
                ..Default::default()
            };
        }

        let rel_min_x = ((visible.left() - paint.image_rect.left())
            / paint.image_rect.width().max(1.0))
        .clamp(0.0, 1.0);
        let rel_max_x = ((visible.right() - paint.image_rect.left())
            / paint.image_rect.width().max(1.0))
        .clamp(0.0, 1.0);
        let rel_min_y = ((visible.top() - paint.image_rect.top())
            / paint.image_rect.height().max(1.0))
        .clamp(0.0, 1.0);
        let rel_max_y = ((visible.bottom() - paint.image_rect.top())
            / paint.image_rect.height().max(1.0))
        .clamp(0.0, 1.0);

        let max_tx = lvl_dim[0].saturating_sub(1) / VIEWPORT_TILE_CONTENT_PX;
        let max_ty = lvl_dim[1].saturating_sub(1) / VIEWPORT_TILE_CONTENT_PX;

        let min_tx = ((rel_min_x * lvl_w).floor() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_tx);
        let max_vis_tx = ((rel_max_x * lvl_w).ceil() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_tx);
        let min_ty = ((rel_min_y * lvl_h).floor() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_ty);
        let max_vis_ty = ((rel_max_y * lvl_h).ceil() as u32 / VIEWPORT_TILE_CONTENT_PX).min(max_ty);

        let center_x = 0.5 * (min_tx as f32 + max_vis_tx as f32);
        let center_y = 0.5 * (min_ty as f32 + max_vis_ty as f32);

        let mut visible_keys = Vec::new();
        for ty in min_ty..=max_vis_ty {
            for tx in min_tx..=max_vis_tx {
                let dist = (tx as f32 - center_x).hypot(ty as f32 - center_y);
                visible_keys.push((dist, tx, ty));
            }
        }
        visible_keys.sort_by(|a, b| a.0.total_cmp(&b.0));

        let ov_tex_id = self
            .overview
            .as_ref()
            .filter(|(g, _)| *g == paint.structural_generation)
            .map(|(_, h)| h.id());

        let tile_side_f = VIEWPORT_TILE_SIZE_PX as f32;
        let guard_f = VIEWPORT_TILE_GUARD_PX as f32;

        let mut ready_count = 0usize;
        let mut gpu_cache_hits = 0u64;
        let mut gpu_cache_misses = 0u64;
        let mut missing_visible_tiles = Vec::new();
        let mut filter_mismatch_tiles = Vec::new();
        let mut stale_visible_tiles = Vec::new();
        let mut keys_to_touch = Vec::new();

        for &(_, tx, ty) in &visible_keys {
            let x0_lvl = (tx * VIEWPORT_TILE_CONTENT_PX) as f32;
            let y0_lvl = (ty * VIEWPORT_TILE_CONTENT_PX) as f32;
            let content_w = lvl_dim[0]
                .saturating_sub(tx * VIEWPORT_TILE_CONTENT_PX)
                .clamp(1, VIEWPORT_TILE_CONTENT_PX);
            let content_h = lvl_dim[1]
                .saturating_sub(ty * VIEWPORT_TILE_CONTENT_PX)
                .clamp(1, VIEWPORT_TILE_CONTENT_PX);
            let x1_lvl = x0_lvl + content_w as f32;
            let y1_lvl = y0_lvl + content_h as f32;

            let sx0 = (x0_lvl / lvl_w).clamp(0.0, 1.0);
            let sx1 = (x1_lvl / lvl_w).clamp(0.0, 1.0);
            let sy0 = (y0_lvl / lvl_h).clamp(0.0, 1.0);
            let sy1 = (y1_lvl / lvl_h).clamp(0.0, 1.0);

            let dst = Rect::from_min_max(
                Pos2::new(
                    paint.image_rect.left() + sx0 * paint.image_rect.width(),
                    paint.image_rect.top() + sy0 * paint.image_rect.height(),
                ),
                Pos2::new(
                    paint.image_rect.left() + sx1 * paint.image_rect.width(),
                    paint.image_rect.top() + sy1 * paint.image_rect.height(),
                ),
            );

            let key = TileKey {
                generation: paint.structural_generation,
                level: active_lod,
                tile_x: tx,
                tile_y: ty,
            };

            if let Some(tile) = self.tiles.get(&key) {
                ready_count += 1;
                gpu_cache_hits += 1;
                keys_to_touch.push(key);
                if tile.stale {
                    stale_visible_tiles.push((tx, ty));
                } else if tile.magnification != desired_filter {
                    filter_mismatch_tiles.push((tx, ty));
                }
                let uv = Rect::from_min_max(
                    Pos2::new(guard_f / tile_side_f, guard_f / tile_side_f),
                    Pos2::new(
                        (guard_f + tile.content_width as f32) / tile_side_f,
                        (guard_f + tile.content_height as f32) / tile_side_f,
                    ),
                );
                crate::paint_transformed_texture_rect(
                    paint.painter,
                    paint.canvas_rect,
                    tile.texture.id(),
                    dst,
                    uv,
                    false,
                    false,
                    0,
                );
            } else {
                gpu_cache_misses += 1;
                missing_visible_tiles.push((tx, ty));
                // Anti-double-compositing: paint overview sub-UV ONLY inside missing tile rect
                if let Some(ov_id) = ov_tex_id {
                    let sub_uv = Rect::from_min_max(Pos2::new(sx0, sy0), Pos2::new(sx1, sy1));
                    crate::paint_transformed_texture_rect(
                        paint.painter,
                        paint.canvas_rect,
                        ov_id,
                        dst,
                        sub_uv,
                        false,
                        false,
                        0,
                    );
                }
            }
        }

        for k in keys_to_touch {
            self.touch_lru(k);
        }

        // 1-tile perimeter prefetch ring beyond viewport edges
        let mut ring_keys = Vec::new();
        let pf_min_tx = min_tx.saturating_sub(1);
        let pf_max_tx = (max_vis_tx + 1).min(max_tx);
        let pf_min_ty = min_ty.saturating_sub(1);
        let pf_max_ty = (max_vis_ty + 1).min(max_ty);
        let seen_vis: HashSet<(u32, u32)> =
            visible_keys.iter().map(|(_, tx, ty)| (*tx, *ty)).collect();
        for ty in pf_min_ty..=pf_max_ty {
            for tx in pf_min_tx..=pf_max_tx {
                if !seen_vis.contains(&(tx, ty)) {
                    let key = TileKey {
                        generation: paint.structural_generation,
                        level: active_lod,
                        tile_x: tx,
                        tile_y: ty,
                    };
                    if self.tiles.get(&key).is_none_or(|t| t.stale) {
                        let dist = (tx as f32 - center_x).hypot(ty as f32 - center_y);
                        ring_keys.push((dist, tx, ty));
                    }
                }
            }
        }
        ring_keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        let missing_prefetch_tiles = ring_keys.into_iter().map(|(_, tx, ty)| (tx, ty)).collect();

        MutableTiledRenderReport {
            active_lod,
            visible_tiles_needed: visible_keys.len(),
            visible_tiles_ready: ready_count,
            gpu_cache_hits,
            gpu_cache_misses,
            missing_visible_tiles,
            missing_prefetch_tiles,
            filter_mismatch_tiles,
            stale_visible_tiles,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_lod_maps_pixel_scale_cleanly_and_caps_budget() {
        assert_eq!(TiledViewportPool::choose_lod(2.0, 4), 0);
        assert_eq!(TiledViewportPool::choose_lod(1.0, 4), 0);
        assert_eq!(TiledViewportPool::choose_lod(0.49, 4), 1);
        assert_eq!(TiledViewportPool::choose_lod(0.24, 4), 2);
        assert_eq!(TiledViewportPool::choose_lod(0.01, 4), 3);

        // 1 MiB tile = 512*512*4 -> budget 10 MiB yields min 8..=10 slots
        let pool = TiledViewportPool::new(10 * 1024 * 1024);
        assert_eq!(pool.budget_bytes(), 10 * 1024 * 1024);
        assert_eq!(pool.cached_count(), 0);
        assert_eq!(
            tile_texture_options_for_scale(3.99).magnification,
            TextureFilter::Linear
        );
        assert_eq!(
            tile_texture_options_for_scale(4.0).magnification,
            TextureFilter::Nearest
        );
    }

    #[test]
    fn mutable_tile_invalidation_only_evicts_intersecting_tiles() {
        let ctx = Context::default();
        let mut pool = TiledViewportPool::new(16 * 1024 * 1024);
        let level_dims = [[2048, 2048], [1024, 1024]];
        let make_upload = || PaddedTileUpload {
            content_width: VIEWPORT_TILE_CONTENT_PX,
            content_height: VIEWPORT_TILE_CONTENT_PX,
            image: ColorImage::new(
                [
                    VIEWPORT_TILE_SIZE_PX as usize,
                    VIEWPORT_TILE_SIZE_PX as usize,
                ],
                vec![
                    Color32::TRANSPARENT;
                    (VIEWPORT_TILE_SIZE_PX * VIEWPORT_TILE_SIZE_PX) as usize
                ],
            ),
        };
        // Upload 4 tiles at LOD 0: (0,0), (1,0), (0,1), (1,1)
        for ty in 0..2 {
            for tx in 0..2 {
                pool.upload_tile_with_options(
                    &ctx,
                    TileKey {
                        generation: 7,
                        level: 0,
                        tile_x: tx,
                        tile_y: ty,
                    },
                    make_upload(),
                    TILE_TEXTURE_OPTIONS,
                );
            }
        }
        assert_eq!(pool.cached_count(), 4);

        // Invalidate a small region strictly inside tile (0, 0) away from its 510px right/bottom border
        let evicted = pool.invalidate_canvas_rect(7, [10, 10, 100, 100], &level_dims);
        assert_eq!(evicted, 1);
        assert!(!pool.has_tile(&TileKey {
            generation: 7,
            level: 0,
            tile_x: 0,
            tile_y: 0
        }));
        assert!(pool.has_tile(&TileKey {
            generation: 7,
            level: 0,
            tile_x: 1,
            tile_y: 0
        }));
        assert!(pool.has_tile(&TileKey {
            generation: 7,
            level: 0,
            tile_x: 1,
            tile_y: 1
        }));

        // Re-uploading tile (0,0) reuses the recycled TextureHandle via glTexSubImage2D
        let reuses_before = pool.gl_sub_image_reuses();
        pool.upload_tile_with_options(
            &ctx,
            TileKey {
                generation: 7,
                level: 0,
                tile_x: 0,
                tile_y: 0,
            },
            make_upload(),
            TILE_TEXTURE_OPTIONS_NEAREST,
        );
        assert_eq!(pool.gl_sub_image_reuses(), reuses_before + 1);
        assert_eq!(
            pool.tile_filter(&TileKey {
                generation: 7,
                level: 0,
                tile_x: 0,
                tile_y: 0
            }),
            Some(TextureFilter::Nearest)
        );
    }

    #[test]
    fn fractional_zoom_anti_double_compositing_and_doc_generation_isolation() {
        use egui::Vec2;

        let ctx = Context::default();
        let mut pool = TiledViewportPool::new(16 * 1024 * 1024);
        let level_dims = [[1024, 600], [512, 300]];
        let gen_a = 101u64;
        let gen_b = 202u64;

        pool.ensure_generation(gen_a);
        pool.upload_overview(&ctx, gen_a, [256, 150], &vec![128u8; 256 * 150 * 4]);
        pool.upload_tile_with_options(
            &ctx,
            TileKey {
                generation: gen_a,
                level: 0,
                tile_x: 0,
                tile_y: 0,
            },
            PaddedTileUpload {
                content_width: VIEWPORT_TILE_CONTENT_PX,
                content_height: VIEWPORT_TILE_CONTENT_PX,
                image: ColorImage::new(
                    [
                        VIEWPORT_TILE_SIZE_PX as usize,
                        VIEWPORT_TILE_SIZE_PX as usize,
                    ],
                    vec![
                        Color32::from_rgba_unmultiplied(10, 20, 30, 128);
                        (VIEWPORT_TILE_SIZE_PX * VIEWPORT_TILE_SIZE_PX) as usize
                    ],
                ),
            },
            tile_texture_options_for_scale(1.33),
        );

        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 900.0));
        // Fractional zoom 1.33x (< 4.0 -> Linear): tile (0,0) ready, remaining 3 tiles missing
        let mut report_133 = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let image_rect =
                Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0 * 1.33, 600.0 * 1.33));
            report_133 = Some(pool.paint_mutable_tiled_canvas(MutableTiledPaintCtx {
                painter: ui.painter(),
                canvas_rect: canvas,
                image_rect,
                structural_generation: gen_a,
                level_dims: &level_dims,
                effective_pixel_scale: 1.33,
            }));
        })
        .drop_without_applying_deltas();
        let report_133 = report_133.unwrap();
        // 1024x600 / 510px content = 3 x 2 = 6 visible tiles
        assert_eq!(report_133.visible_tiles_needed, 6);
        assert_eq!(report_133.visible_tiles_ready, 1);
        assert_eq!(report_133.missing_visible_tiles.len(), 5);
        assert!(!report_133.missing_visible_tiles.contains(&(0, 0)));
        assert!(report_133.filter_mismatch_tiles.is_empty());

        // Fractional zoom 4.25x (>= 4.0 -> Nearest): existing Linear tile (0,0) flagged as filter mismatch
        let mut report_425 = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let image_rect =
                Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0 * 4.25, 600.0 * 4.25));
            report_425 = Some(pool.paint_mutable_tiled_canvas(MutableTiledPaintCtx {
                painter: ui.painter(),
                canvas_rect: canvas,
                image_rect,
                structural_generation: gen_a,
                level_dims: &level_dims,
                effective_pixel_scale: 4.25,
            }));
        })
        .drop_without_applying_deltas();
        assert!(report_425.unwrap().filter_mismatch_tiles.contains(&(0, 0)));

        // Switching to another document's generation isolates GPU pool cleanly
        pool.ensure_generation(gen_b);
        assert!(!pool.has_overview_generation(gen_a));
        assert_eq!(pool.cached_count(), 0);
    }

    #[test]
    fn mark_canvas_rect_stale_keeps_tile_visible_and_updates_in_place() {
        use egui::Vec2;

        let ctx = Context::default();
        let mut pool = TiledViewportPool::new(16 * 1024 * 1024);
        let level_dims = [[1024, 1024], [512, 512]];
        let doc_gen = 55u64;
        let key = TileKey {
            generation: doc_gen,
            level: 0,
            tile_x: 0,
            tile_y: 0,
        };
        let make_upload = || PaddedTileUpload {
            content_width: VIEWPORT_TILE_CONTENT_PX,
            content_height: VIEWPORT_TILE_CONTENT_PX,
            image: ColorImage::new(
                [
                    VIEWPORT_TILE_SIZE_PX as usize,
                    VIEWPORT_TILE_SIZE_PX as usize,
                ],
                vec![
                    Color32::from_rgba_unmultiplied(100, 150, 200, 255);
                    (VIEWPORT_TILE_SIZE_PX * VIEWPORT_TILE_SIZE_PX) as usize
                ],
            ),
        };

        pool.upload_tile_with_options(&ctx, key, make_upload(), TILE_TEXTURE_OPTIONS);
        assert!(pool.has_tile(&key));
        assert!(!pool.is_tile_stale(&key));

        // Marking stale keeps tile resident so canvas never flashes blank/overview
        let marked = pool.mark_canvas_rect_stale(doc_gen, [10, 10, 100, 100], &level_dims);
        assert_eq!(marked, 1);
        assert!(pool.has_tile(&key));
        assert!(pool.is_tile_stale(&key));

        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 600.0));
        let mut report = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            report = Some(pool.paint_mutable_tiled_canvas(MutableTiledPaintCtx {
                painter: ui.painter(),
                canvas_rect: canvas,
                image_rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 1024.0)),
                structural_generation: doc_gen,
                level_dims: &level_dims,
                effective_pixel_scale: 1.0,
            }));
        })
        .drop_without_applying_deltas();
        let report = report.unwrap();
        assert!(!report.missing_visible_tiles.contains(&(0, 0)));
        assert!(report.stale_visible_tiles.contains(&(0, 0)));

        // Re-uploading updates in-place via glTexSubImage2D and clears stale flag
        let reuses_before = pool.gl_sub_image_reuses();
        pool.upload_tile_with_options(&ctx, key, make_upload(), TILE_TEXTURE_OPTIONS);
        assert_eq!(pool.gl_sub_image_reuses(), reuses_before + 1);
        assert!(!pool.is_tile_stale(&key));
    }
}
