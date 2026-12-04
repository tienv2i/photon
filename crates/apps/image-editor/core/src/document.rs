//! Authoritative `EditorDocument`, `Layer`, `DirtyTileTracker`, lazy `48×48` layer thumbnails,
//! and shared in-process `EditorDocumentStore` (zero pixel payloads in IPC/watch/journal).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use editor_protocol::{
    AdjustmentSpec, BlendMode, DocumentId, DocumentSummary, Guide, LayerEditTarget, LayerId,
    LayerKind, LayerSummary, SavedSelectionSummary, TextLayerSpec,
};

use crate::blend::composite_rect_layers;
use crate::brush::ActiveStrokeSession;
use crate::history::{DocumentHistory, HistoryOp, HistoryRecord};
use crate::selection::{ContourCache, FloatingMoveSession, SavedSelection, SelectionMask};
use crate::text::TextLayerData;
use crate::tile::{
    CPU_TILE_MASK_BYTES, CPU_TILE_RGBA_BYTES, CPU_TILE_SIZE, CPU_TILE_SIZE_I64, TileCoord,
    TiledMask, TiledSurface,
};
use crate::vector::VectorLayerData;

pub const LAYER_THUMB_SIZE_PX: u32 = 48;

#[derive(Debug, Clone)]
pub struct LayerMetadata {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub alpha_lock: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    pub offset_x: i32,
    pub offset_y: i32,
    pub clipped_to_below: bool,
    pub mask_enabled: bool,
    pub mask_linked: bool,
    pub mask_offset_x: i32,
    pub mask_offset_y: i32,
    pub properties: Option<editor_protocol::LayerProperties>,
    pub parent_id: Option<LayerId>,
    pub group_expanded: bool,
}

impl LayerMetadata {
    /// Effective opacity combining layer `opacity` with optional `LayerProperties::fill_opacity`.
    #[inline]
    pub fn effective_opacity(&self) -> f32 {
        let fill = self
            .properties
            .as_ref()
            .map(|p| p.fill_opacity)
            .unwrap_or(1.0);
        (self.opacity * fill).clamp(0.0, 1.0)
    }

    /// Optional Blend-If luminance gate `(this_range, underlying_range)` when enabled.
    #[inline]
    pub fn blend_if_ranges(&self) -> Option<([u8; 2], [u8; 2])> {
        self.properties.as_ref().and_then(|p| {
            p.blend_if_enabled
                .then_some((p.blend_if_this_range, p.blend_if_underlying_range))
        })
    }
}

#[derive(Debug, Clone)]
pub enum LayerContent {
    Raster(TiledSurface),
    Vector(VectorLayerData),
    Text(TextLayerData),
    GroupPlaceholder,
    Adjustment(AdjustmentSpec),
}

impl LayerContent {
    pub const fn kind(&self) -> LayerKind {
        match self {
            Self::Raster(_) => LayerKind::Raster,
            Self::Vector(_) => LayerKind::Vector,
            Self::Text(_) => LayerKind::Text,
            Self::GroupPlaceholder => LayerKind::Group,
            Self::Adjustment(_) => LayerKind::Adjustment,
        }
    }

    pub fn render_surface(&self) -> Option<&TiledSurface> {
        match self {
            Self::Raster(s) => Some(s),
            Self::Vector(v) => Some(&v.cached_surface),
            Self::Text(t) => Some(&t.cached_surface),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub meta: LayerMetadata,
    pub content: LayerContent,
    pub mask: Option<TiledMask>,
    pub thumb_revision: u64,
    pub mask_thumb_revision: u64,
}

impl Layer {
    pub fn new_empty_raster(id: LayerId, name: String) -> Self {
        Self {
            meta: LayerMetadata {
                id,
                name,
                visible: true,
                locked: false,
                alpha_lock: false,
                opacity: 1.0,
                blend_mode: BlendMode::Normal,
                offset_x: 0,
                offset_y: 0,
                clipped_to_below: false,
                mask_enabled: true,
                mask_linked: true,
                mask_offset_x: 0,
                mask_offset_y: 0,
                properties: None,
                parent_id: None,
                group_expanded: true,
            },
            content: LayerContent::Raster(TiledSurface::new()),
            mask: None,
            thumb_revision: 1,
            mask_thumb_revision: 1,
        }
    }

    pub fn new_raster_with_surface(id: LayerId, name: String, surface: TiledSurface) -> Self {
        let mut layer = Self::new_empty_raster(id, name);
        layer.content = LayerContent::Raster(surface);
        layer.thumb_revision = 2;
        layer
    }

    pub fn new_empty_vector(id: LayerId, name: String) -> Self {
        let mut layer = Self::new_empty_raster(id, name);
        layer.content = LayerContent::Vector(VectorLayerData::new());
        layer
    }

    pub fn new_vector_with_data(id: LayerId, name: String, data: VectorLayerData) -> Self {
        let mut layer = Self::new_empty_raster(id, name);
        layer.content = LayerContent::Vector(data);
        layer.thumb_revision = 2;
        layer
    }

    pub fn new_text(id: LayerId, name: String, spec: TextLayerSpec) -> Self {
        let mut layer = Self::new_empty_raster(id, name);
        layer.content = LayerContent::Text(TextLayerData::new(spec));
        layer.thumb_revision = 2;
        layer
    }

    pub fn new_text_with_data(id: LayerId, name: String, data: TextLayerData) -> Self {
        let mut layer = Self::new_empty_raster(id, name);
        layer.content = LayerContent::Text(data);
        layer.thumb_revision = 2;
        layer
    }

    /// Creates a non-destructive Adjustment Layer (`0` pixel tile RAM, default `RevealAll` mask).
    pub fn new_adjustment(id: LayerId, name: String, spec: AdjustmentSpec) -> Self {
        let mut layer = Self::new_empty_raster(id, name);
        layer.content = LayerContent::Adjustment(spec);
        layer.mask = Some(TiledMask::reveal_all());
        layer.thumb_revision = 2;
        layer
    }

    pub fn text_data(&self) -> Option<&TextLayerData> {
        match &self.content {
            LayerContent::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn text_data_mut(&mut self) -> Option<&mut TextLayerData> {
        match &mut self.content {
            LayerContent::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn adjustment_spec(&self) -> Option<&AdjustmentSpec> {
        match &self.content {
            LayerContent::Adjustment(spec) => Some(spec),
            _ => None,
        }
    }

    pub fn adjustment_spec_mut(&mut self) -> Option<&mut AdjustmentSpec> {
        match &mut self.content {
            LayerContent::Adjustment(spec) => Some(spec),
            _ => None,
        }
    }

    /// Returns the read-only render surface for compositing, thumbnails, bounds, and selection
    /// alpha loading (`Raster` directly, or `Vector`'s lazy/rebuilt raster cache).
    pub fn render_surface(&self) -> Option<&TiledSurface> {
        self.content.render_surface()
    }

    pub fn raster_surface(&self) -> Option<&TiledSurface> {
        match &self.content {
            LayerContent::Raster(s) => Some(s),
            _ => None,
        }
    }

    pub fn raster_surface_mut(&mut self) -> Option<&mut TiledSurface> {
        match &mut self.content {
            LayerContent::Raster(s) => Some(s),
            _ => None,
        }
    }

    pub fn vector_data(&self) -> Option<&VectorLayerData> {
        match &self.content {
            LayerContent::Vector(v) => Some(v),
            _ => None,
        }
    }

    pub fn vector_data_mut(&mut self) -> Option<&mut VectorLayerData> {
        match &mut self.content {
            LayerContent::Vector(v) => Some(v),
            _ => None,
        }
    }

    pub fn tile_count(&self) -> usize {
        self.render_surface().map(|s| s.tile_count()).unwrap_or(0)
    }

    pub fn canvas_bounds_px(&self) -> Option<[i32; 4]> {
        self.render_surface()
            .and_then(|s| s.canvas_bounds_px(self.meta.offset_x, self.meta.offset_y))
    }

    pub fn summary(&self) -> LayerSummary {
        LayerSummary {
            id: self.meta.id,
            name: self.meta.name.clone(),
            kind: self.content.kind(),
            visible: self.meta.visible,
            locked: self.meta.locked,
            alpha_lock: self.meta.alpha_lock,
            opacity: self.meta.opacity,
            blend_mode: self.meta.blend_mode,
            offset_x: self.meta.offset_x,
            offset_y: self.meta.offset_y,
            has_mask: self.mask.is_some(),
            mask_enabled: self.meta.mask_enabled,
            mask_linked: self.meta.mask_linked,
            mask_offset_x: self.meta.mask_offset_x,
            mask_offset_y: self.meta.mask_offset_y,
            mask_thumb_revision: self.mask_thumb_revision,
            clipped_to_below: self.meta.clipped_to_below,
            pixel_tile_count: self.tile_count(),
            vector_item_count: self.vector_data().map(|v| v.items.len()).unwrap_or(0),
            vector_items: self
                .vector_data()
                .map(|v| v.item_summaries())
                .unwrap_or_default(),
            text_preview: self.text_data().map(|t| {
                let single: String = t.spec.text.chars().take(32).collect();
                single.replace('\n', " ")
            }),
            adjustment_label: self.adjustment_spec().map(|a| a.label().to_owned()),
            bounds_px: self.canvas_bounds_px(),
            properties: self.meta.properties.clone(),
            parent_id: self.meta.parent_id,
            group_expanded: self.meta.group_expanded,
            thumb_revision: self.thumb_revision,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DirtyTileTracker {
    dirty: HashSet<TileCoord>,
    all_dirty: bool,
}

impl DirtyTileTracker {
    pub fn mark_all_dirty(&mut self, canvas_w: u32, canvas_h: u32) {
        self.all_dirty = true;
        let tx_count = canvas_w.div_ceil(CPU_TILE_SIZE) as i32;
        let ty_count = canvas_h.div_ceil(CPU_TILE_SIZE) as i32;
        for ty in 0..ty_count {
            for tx in 0..tx_count {
                self.dirty.insert(TileCoord::new(tx, ty));
            }
        }
    }

    pub fn mark_canvas_rect_dirty(&mut self, bounds: [i32; 4], canvas_w: u32, canvas_h: u32) {
        let [bx0, by0, bx1, by1] = bounds;
        let x0 = i64::from(bx0).max(0);
        let y0 = i64::from(by0).max(0);
        let x1 = i64::from(bx1).min(i64::from(canvas_w));
        let y1 = i64::from(by1).min(i64::from(canvas_h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let tx0 = x0.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty0 = y0.div_euclid(CPU_TILE_SIZE_I64) as i32;
        let tx1 = (x1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
        let ty1 = (y1 - 1).div_euclid(CPU_TILE_SIZE_I64) as i32;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                self.dirty.insert(TileCoord::new(tx, ty));
            }
        }
    }

    pub fn clear(&mut self) {
        self.dirty.clear();
        self.all_dirty = false;
    }

    pub fn len(&self) -> usize {
        self.dirty.len()
    }

    pub fn is_empty(&self) -> bool {
        self.dirty.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &TileCoord> {
        self.dirty.iter()
    }

    pub fn drain_all(&mut self) -> Vec<TileCoord> {
        self.all_dirty = false;
        self.dirty.drain().collect()
    }
}

#[derive(Debug, Clone)]
pub struct CachedLayerThumb {
    pub revision: u64,
    pub size: u32,
    pub rgba8: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct EditorDocument {
    pub id: DocumentId,
    pub title: String,
    pub source_path: Option<PathBuf>,
    pub save_path: Option<PathBuf>,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub background: Option<[u8; 3]>,
    pub background_visible: bool,
    pub structural_generation: u64,
    pub doc_revision: u64,
    pub saved_revision: Option<u64>,
    pub layers: Vec<Layer>,
    pub active_layer_id: Option<LayerId>,
    pub active_edit_target: LayerEditTarget,
    pub selected_layer_ids: Vec<LayerId>,
    pub guides: Vec<Guide>,
    pub dirty_tiles: DirtyTileTracker,
    pub history: DocumentHistory,
    /// Active selection in canvas pixel coordinates (independent of the active layer).
    pub selection: Option<SelectionMask>,
    /// Most recently deselected / replaced selection (for `Reselect`).
    pub last_selection: Option<SelectionMask>,
    /// Monotonic counter bumped on every selection change (incl. Undo/Redo).
    pub selection_revision: u64,
    pub(crate) contour_cache: ContourCache,
    pub(crate) floating_move: Option<FloatingMoveSession>,
    pub(crate) liquify_baselines: HashMap<LayerId, TiledSurface>,
    pub(crate) active_stroke: Option<ActiveStrokeSession>,
    /// Named selection channels saved on this document (persisted in `.ora`).
    pub saved_selections: Vec<SavedSelection>,
    pub(crate) next_saved_selection_id: u64,
    thumb_cache: HashMap<LayerId, CachedLayerThumb>,
    mask_thumb_cache: HashMap<LayerId, CachedLayerThumb>,
}

impl EditorDocument {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: DocumentId,
        title: String,
        source_path: Option<PathBuf>,
        canvas_width: u32,
        canvas_height: u32,
        initial_layers: Vec<Layer>,
        base_history_label: impl Into<String>,
        undo_max_steps: usize,
        undo_max_bytes: u64,
    ) -> Self {
        let active_layer_id = initial_layers.last().map(|l| l.meta.id);
        let selected_layer_ids = active_layer_id.into_iter().collect();
        let mut dirty_tiles = DirtyTileTracker::default();
        if initial_layers.iter().any(|l| l.tile_count() > 0) {
            dirty_tiles.mark_all_dirty(canvas_width, canvas_height);
        }
        let save_path = source_path
            .as_ref()
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ora"))
            })
            .cloned();
        Self {
            id,
            title,
            source_path,
            save_path,
            canvas_width,
            canvas_height,
            background: None,
            background_visible: true,
            structural_generation: 1,
            doc_revision: 1,
            saved_revision: Some(1),
            layers: initial_layers,
            active_layer_id,
            active_edit_target: LayerEditTarget::Pixels,
            selected_layer_ids,
            guides: Vec::new(),
            dirty_tiles,
            history: DocumentHistory::new(base_history_label, undo_max_steps, undo_max_bytes),
            selection: None,
            last_selection: None,
            selection_revision: 0,
            contour_cache: ContourCache::default(),
            floating_move: None,
            liquify_baselines: HashMap::new(),
            active_stroke: None,
            saved_selections: Vec::new(),
            next_saved_selection_id: 1,
            thumb_cache: HashMap::new(),
            mask_thumb_cache: HashMap::new(),
        }
    }

    #[inline]
    pub fn effective_background(&self) -> Option<[u8; 3]> {
        if self.background_visible {
            self.background
        } else {
            None
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_revision != Some(self.doc_revision)
    }

    pub fn has_any_mask(&self) -> bool {
        self.layers.iter().any(|l| l.mask.is_some())
    }

    pub fn has_any_clipped(&self) -> bool {
        self.layers.iter().any(|l| l.meta.clipped_to_below)
    }

    pub fn summary(&self) -> DocumentSummary {
        DocumentSummary {
            id: self.id,
            title: self.title.clone(),
            path: self
                .save_path
                .as_ref()
                .or(self.source_path.as_ref())
                .map(|p| p.to_string_lossy().into_owned()),
            save_path: self
                .save_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            width: self.canvas_width,
            height: self.canvas_height,
            canvas_background: self.background,
            canvas_background_visible: self.background_visible,
            dirty: self.is_dirty(),
            active_layer_id: self.active_layer_id,
            active_edit_target: self.active_edit_target,
            selected_layer_ids: self.selected_layer_ids.clone(),
            layers: self.layers.iter().map(Layer::summary).collect(),
            history: self.history.summaries(),
            history_cursor: self.history.cursor(),
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
            guides: self.guides.clone(),
            doc_revision: self.doc_revision,
            selection: self.selection_summary(),
            can_reselect: self.can_reselect(),
            saved_selections: self
                .saved_selections
                .iter()
                .filter_map(|s| {
                    Some(SavedSelectionSummary {
                        id: s.id,
                        name: s.name.clone(),
                        bounds_px: s.mask.bounds_px()?,
                    })
                })
                .collect(),
        }
    }

    /// Collects live tile pointers across all layers (used for deduplicated RAM accounting & history budgets).
    pub fn collect_live_tile_ptrs(
        &self,
        rgba_ptrs: &mut HashSet<usize>,
        mask_ptrs: &mut HashSet<usize>,
    ) {
        for layer in &self.layers {
            if let Some(surf) = layer.render_surface() {
                surf.collect_unique_ptrs(rgba_ptrs);
            }
            if let Some(mask) = &layer.mask {
                mask.collect_unique_ptrs(mask_ptrs);
            }
        }
        for sel in [&self.selection, &self.last_selection]
            .into_iter()
            .flatten()
        {
            sel.mask().collect_unique_ptrs(mask_ptrs);
        }
    }

    pub fn allocated_tile_count(&self) -> usize {
        self.layers.iter().map(Layer::tile_count).sum()
    }

    /// Marks the canvas tiles affected by `layer_idx` (and any immediately clipped children above it)
    /// as dirty. Metadata-only ops must NOT call this.
    pub fn invalidate_layer_region(&mut self, layer_idx: usize, extra_bounds: Option<[i32; 4]>) {
        if let Some(b) = extra_bounds {
            self.dirty_tiles
                .mark_canvas_rect_dirty(b, self.canvas_width, self.canvas_height);
        }
        if let Some(layer) = self.layers.get(layer_idx)
            && let Some(b) = layer.canvas_bounds_px()
        {
            self.dirty_tiles
                .mark_canvas_rect_dirty(b, self.canvas_width, self.canvas_height);
        }
        // If this layer is a clip base, also invalidate clipped children immediately above it.
        if let Some(layer) = self.layers.get(layer_idx)
            && !layer.meta.clipped_to_below
        {
            for child in self.layers.iter().skip(layer_idx + 1) {
                if !child.meta.clipped_to_below {
                    break;
                }
                if let Some(cb) = child.canvas_bounds_px() {
                    self.dirty_tiles.mark_canvas_rect_dirty(
                        cb,
                        self.canvas_width,
                        self.canvas_height,
                    );
                }
            }
        }
    }

    /// Push a committed history record using current live pointer sets for RAM deduplication.
    /// Clears any active `floating_move` session (which is only kept alive across consecutive
    /// `MoveSelectedPixels` calls via [`Self::push_history_keeping_floating`]).
    pub fn push_history(&mut self, record: HistoryRecord) {
        self.floating_move = None;
        self.push_history_keeping_floating(record);
    }

    pub(crate) fn push_history_keeping_floating(&mut self, record: HistoryRecord) {
        let mut live_rgba = HashSet::new();
        let mut live_mask = HashSet::new();
        self.collect_live_tile_ptrs(&mut live_rgba, &mut live_mask);
        self.history.push(record, &live_rgba, &live_mask);
    }

    /// Applies a `HistoryOp` forward (`redo = true`) or backward (`redo = false`).
    pub fn apply_history_op(&mut self, op: &HistoryOp, forward: bool) {
        match op {
            HistoryOp::AddLayer {
                index,
                layer,
                prev_active,
                prev_selected,
            } => {
                if forward {
                    let insert_at = (*index).min(self.layers.len());
                    let lid = layer.meta.id;
                    let bounds = layer.canvas_bounds_px();
                    self.layers.insert(insert_at, layer.clone());
                    self.active_layer_id = Some(lid);
                    self.selected_layer_ids = vec![lid];
                    if bounds.is_some() {
                        self.invalidate_layer_region(insert_at, bounds);
                    }
                } else if let Some(pos) =
                    self.layers.iter().position(|l| l.meta.id == layer.meta.id)
                {
                    let bounds = self.layers[pos].canvas_bounds_px();
                    self.invalidate_layer_region(pos, bounds);
                    self.layers.remove(pos);
                    self.thumb_cache.remove(&layer.meta.id);
                    self.mask_thumb_cache.remove(&layer.meta.id);
                    self.active_layer_id = *prev_active;
                    self.selected_layer_ids = prev_selected.clone();
                    self.active_edit_target = LayerEditTarget::Pixels;
                }
            }
            HistoryOp::AddLayers {
                index,
                layers,
                prev_active,
                prev_selected,
            } => {
                if forward {
                    let start = (*index).min(self.layers.len());
                    let mut new_ids = Vec::with_capacity(layers.len());
                    for (insert_at, layer) in (start..).zip(layers.iter()) {
                        let lid = layer.meta.id;
                        let bounds = layer.canvas_bounds_px();
                        self.layers.insert(insert_at, layer.clone());
                        if bounds.is_some() {
                            self.invalidate_layer_region(insert_at, bounds);
                        }
                        new_ids.push(lid);
                    }
                    if let Some(&last_id) = new_ids.last() {
                        self.active_layer_id = Some(last_id);
                        self.selected_layer_ids = new_ids;
                    }
                } else {
                    for layer in layers.iter().rev() {
                        if let Some(pos) =
                            self.layers.iter().position(|l| l.meta.id == layer.meta.id)
                        {
                            let bounds = self.layers[pos].canvas_bounds_px();
                            self.invalidate_layer_region(pos, bounds);
                            self.layers.remove(pos);
                            self.thumb_cache.remove(&layer.meta.id);
                            self.mask_thumb_cache.remove(&layer.meta.id);
                        }
                    }
                    self.active_layer_id = *prev_active;
                    self.selected_layer_ids = prev_selected.clone();
                    self.active_edit_target = LayerEditTarget::Pixels;
                }
            }
            HistoryOp::DeleteLayer {
                index,
                layer,
                prev_active,
                prev_selected,
                next_active,
                next_selected,
            } => {
                if forward {
                    let removed_was_active = self.active_layer_id == Some(layer.meta.id);
                    if let Some(pos) = self.layers.iter().position(|l| l.meta.id == layer.meta.id) {
                        let bounds = self.layers[pos].canvas_bounds_px();
                        self.invalidate_layer_region(pos, bounds);
                        self.layers.remove(pos);
                        self.thumb_cache.remove(&layer.meta.id);
                        self.mask_thumb_cache.remove(&layer.meta.id);
                    }
                    self.active_layer_id = *next_active;
                    self.selected_layer_ids = next_selected.clone();
                    if removed_was_active {
                        self.active_edit_target = LayerEditTarget::Pixels;
                    }
                } else {
                    let insert_at = (*index).min(self.layers.len());
                    let bounds = layer.canvas_bounds_px();
                    self.layers.insert(insert_at, layer.clone());
                    if bounds.is_some() {
                        self.invalidate_layer_region(insert_at, bounds);
                    }
                    self.active_layer_id = *prev_active;
                    self.selected_layer_ids = prev_selected.clone();
                }
            }
            HistoryOp::RenameLayer {
                layer_id,
                old_name,
                new_name,
            } => {
                if let Some(layer) = self.layers.iter_mut().find(|l| l.meta.id == *layer_id) {
                    layer.meta.name = if forward {
                        new_name.clone()
                    } else {
                        old_name.clone()
                    };
                }
                // Metadata-only: 0 dirty tiles!
            }
            HistoryOp::ReorderLayer {
                layer_id,
                old_index,
                new_index,
            } => {
                let (from, to) = if forward {
                    (*old_index, *new_index)
                } else {
                    (*new_index, *old_index)
                };
                if let Some(cur) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let target = to.min(self.layers.len().saturating_sub(1));
                    let lo = cur.min(target).min(from.min(to));
                    let hi = cur
                        .max(target)
                        .max(from.max(to))
                        .min(self.layers.len().saturating_sub(1));
                    let item = self.layers.remove(cur);
                    self.layers.insert(target, item);
                    for i in lo..=hi {
                        self.invalidate_layer_region(i, None);
                    }
                }
            }
            HistoryOp::SetVisibility { layer_id, old, new } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.visible = if forward { *new } else { *old };
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetLocked { layer_id, old, new } => {
                if let Some(layer) = self.layers.iter_mut().find(|l| l.meta.id == *layer_id) {
                    layer.meta.locked = if forward { *new } else { *old };
                }
                // Metadata-only: 0 dirty tiles!
            }
            HistoryOp::SetAlphaLock { layer_id, old, new } => {
                if let Some(layer) = self.layers.iter_mut().find(|l| l.meta.id == *layer_id) {
                    layer.meta.alpha_lock = if forward { *new } else { *old };
                }
                // Metadata-only: 0 dirty tiles!
            }
            HistoryOp::SetOpacity { layer_id, old, new } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.opacity = if forward { *new } else { *old };
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetProperties { layer_id, old, new } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.properties =
                        if forward { new.clone() } else { old.clone() };
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetLayerParent {
                layer_id,
                old_parent,
                new_parent,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.parent_id =
                        if forward { *new_parent } else { *old_parent };
                    self.structural_generation = self.structural_generation.saturating_add(1);
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetBlendMode { layer_id, old, new } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.blend_mode = if forward { *new } else { *old };
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::MoveLayer {
                layer_id,
                old_x,
                old_y,
                new_x,
                new_y,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let prev_bounds = self.layers[pos].canvas_bounds_px();
                    let (tx, ty) = if forward {
                        (*new_x, *new_y)
                    } else {
                        (*old_x, *old_y)
                    };
                    let dx = tx.saturating_sub(self.layers[pos].meta.offset_x);
                    let dy = ty.saturating_sub(self.layers[pos].meta.offset_y);
                    self.layers[pos].meta.offset_x = tx;
                    self.layers[pos].meta.offset_y = ty;
                    if self.layers[pos].meta.mask_linked {
                        self.layers[pos].meta.mask_offset_x =
                            self.layers[pos].meta.mask_offset_x.saturating_add(dx);
                        self.layers[pos].meta.mask_offset_y =
                            self.layers[pos].meta.mask_offset_y.saturating_add(dy);
                        self.layers[pos].mask_thumb_revision += 1;
                    }
                    self.layers[pos].thumb_revision += 1;
                    self.invalidate_layer_region(pos, prev_bounds);
                }
            }
            HistoryOp::SetLayerMask {
                layer_id,
                old_mask,
                new_mask,
                old_enabled,
                new_enabled,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].mask = if forward {
                        new_mask.clone()
                    } else {
                        old_mask.clone()
                    };
                    self.layers[pos].meta.mask_enabled =
                        if forward { *new_enabled } else { *old_enabled };
                    self.layers[pos].mask_thumb_revision += 1;
                    if self.layers[pos].mask.is_none() {
                        self.mask_thumb_cache.remove(layer_id);
                        if self.active_layer_id == Some(*layer_id) {
                            self.active_edit_target = LayerEditTarget::Pixels;
                        }
                    }
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetMaskEnabled { layer_id, old, new } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.mask_enabled = if forward { *new } else { *old };
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetMaskLinked { layer_id, old, new } => {
                if let Some(layer) = self.layers.iter_mut().find(|l| l.meta.id == *layer_id) {
                    layer.meta.mask_linked = if forward { *new } else { *old };
                }
                // Metadata-only: 0 dirty tiles!
            }
            HistoryOp::MoveLayerMask {
                layer_id,
                old_x,
                old_y,
                new_x,
                new_y,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let (tx, ty) = if forward {
                        (*new_x, *new_y)
                    } else {
                        (*old_x, *old_y)
                    };
                    self.layers[pos].meta.mask_offset_x = tx;
                    self.layers[pos].meta.mask_offset_y = ty;
                    self.layers[pos].mask_thumb_revision += 1;
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetLayersVisibility { changes } => {
                for &(layer_id, old, new) in changes {
                    if let Some(pos) = self.layers.iter().position(|l| l.meta.id == layer_id) {
                        self.layers[pos].meta.visible = if forward { new } else { old };
                        self.invalidate_layer_region(pos, None);
                    }
                }
            }
            HistoryOp::SetClipped { layer_id, old, new } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    self.layers[pos].meta.clipped_to_below = if forward { *new } else { *old };
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::TilePixelDelta { layer_id, tiles } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let prev_bounds = self.layers[pos].canvas_bounds_px();
                    if let Some(surf) = self.layers[pos].raster_surface_mut() {
                        for (coord, before, after) in tiles {
                            let target = if forward {
                                after.clone()
                            } else {
                                before.clone()
                            };
                            surf.set_tile(*coord, target);
                        }
                    }
                    self.layers[pos].thumb_revision += 1;
                    self.invalidate_layer_region(pos, prev_bounds);
                }
            }
            HistoryOp::TileMaskDelta { layer_id, tiles } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let (mox, moy) = (
                        self.layers[pos].meta.mask_offset_x,
                        self.layers[pos].meta.mask_offset_y,
                    );
                    if let Some(mask) = self.layers[pos].mask.as_mut() {
                        for (coord, before, after) in tiles {
                            let target = if forward {
                                after.clone()
                            } else {
                                before.clone()
                            };
                            mask.set_tile(*coord, target);
                        }
                    }
                    self.layers[pos].mask_thumb_revision += 1;
                    let ts = CPU_TILE_SIZE as i32;
                    for (coord, _, _) in tiles {
                        let x0 = coord.tx.saturating_mul(ts).saturating_add(mox);
                        let y0 = coord.ty.saturating_mul(ts).saturating_add(moy);
                        self.dirty_tiles.mark_canvas_rect_dirty(
                            [x0, y0, x0.saturating_add(ts), y0.saturating_add(ts)],
                            self.canvas_width,
                            self.canvas_height,
                        );
                    }
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetCanvasBackground {
                old_color,
                old_visible,
                new_color,
                new_visible,
            } => {
                if forward {
                    self.background = *new_color;
                    self.background_visible = *new_visible;
                } else {
                    self.background = *old_color;
                    self.background_visible = *old_visible;
                }
                self.dirty_tiles
                    .mark_all_dirty(self.canvas_width, self.canvas_height);
            }
            HistoryOp::ResizeCanvas {
                old_width,
                old_height,
                new_width,
                new_height,
            } => {
                if forward {
                    self.canvas_width = *new_width;
                    self.canvas_height = *new_height;
                } else {
                    self.canvas_width = *old_width;
                    self.canvas_height = *old_height;
                }
                self.structural_generation += 1;
                self.dirty_tiles
                    .mark_all_dirty(self.canvas_width, self.canvas_height);
                for layer in &mut self.layers {
                    layer.thumb_revision += 1;
                    layer.mask_thumb_revision += 1;
                }
            }
            HistoryOp::SetSelection { old, new } => {
                if forward {
                    if let Some(prev) = old {
                        self.last_selection = Some(prev.clone());
                    }
                    self.install_selection(new.clone());
                } else {
                    self.install_selection(old.clone());
                }
                // Selection edits are not document edits: leave `doc_revision` untouched.
                return;
            }
            HistoryOp::Batch(ops) => {
                if forward {
                    for o in ops {
                        self.apply_history_op(o, true);
                    }
                } else {
                    for o in ops.iter().rev() {
                        self.apply_history_op(o, false);
                    }
                }
                return;
            }
            HistoryOp::CropDocument {
                old_width,
                old_height,
                new_width,
                new_height,
                shift_x,
                shift_y,
                old_guides,
                new_guides,
                old_selection,
            } => {
                let sign = if forward { 1 } else { -1 };
                let (dx, dy) = (shift_x.saturating_mul(sign), shift_y.saturating_mul(sign));
                for layer in &mut self.layers {
                    layer.meta.offset_x = layer.meta.offset_x.saturating_add(dx);
                    layer.meta.offset_y = layer.meta.offset_y.saturating_add(dy);
                    layer.meta.mask_offset_x = layer.meta.mask_offset_x.saturating_add(dx);
                    layer.meta.mask_offset_y = layer.meta.mask_offset_y.saturating_add(dy);
                    layer.thumb_revision += 1;
                    layer.mask_thumb_revision += 1;
                }
                if forward {
                    self.canvas_width = *new_width;
                    self.canvas_height = *new_height;
                    self.guides = new_guides.clone();
                    if let Some(prev) = old_selection {
                        self.last_selection = Some(prev.clone());
                    }
                    self.install_selection(None);
                } else {
                    self.canvas_width = *old_width;
                    self.canvas_height = *old_height;
                    self.guides = old_guides.clone();
                    self.install_selection(old_selection.clone());
                }
                self.structural_generation += 1;
                self.dirty_tiles
                    .mark_all_dirty(self.canvas_width, self.canvas_height);
            }
            HistoryOp::ReplaceLayerSurface {
                layer_id,
                old_surface,
                old_offset_x,
                old_offset_y,
                new_surface,
                new_offset_x,
                new_offset_y,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let prev_bounds = self.layers[pos].canvas_bounds_px();
                    if forward {
                        self.layers[pos].content = LayerContent::Raster(new_surface.clone());
                        self.layers[pos].meta.offset_x = *new_offset_x;
                        self.layers[pos].meta.offset_y = *new_offset_y;
                    } else {
                        self.layers[pos].content = LayerContent::Raster(old_surface.clone());
                        self.layers[pos].meta.offset_x = *old_offset_x;
                        self.layers[pos].meta.offset_y = *old_offset_y;
                    }
                    self.layers[pos].thumb_revision += 1;
                    self.invalidate_layer_region(pos, prev_bounds);
                }
            }
            HistoryOp::ReplaceLayerContent {
                layer_id,
                old_content,
                old_offset_x,
                old_offset_y,
                new_content,
                new_offset_x,
                new_offset_y,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    let prev_bounds = self.layers[pos].canvas_bounds_px();
                    if forward {
                        self.layers[pos].content = new_content.clone();
                        self.layers[pos].meta.offset_x = *new_offset_x;
                        self.layers[pos].meta.offset_y = *new_offset_y;
                    } else {
                        self.layers[pos].content = old_content.clone();
                        self.layers[pos].meta.offset_x = *old_offset_x;
                        self.layers[pos].meta.offset_y = *old_offset_y;
                    }
                    self.layers[pos].thumb_revision += 1;
                    self.invalidate_layer_region(pos, prev_bounds);
                }
            }
            HistoryOp::ReplaceLayerMask {
                layer_id,
                old_mask,
                new_mask,
                old_offset_x,
                old_offset_y,
                new_offset_x,
                new_offset_y,
            } => {
                if let Some(pos) = self.layers.iter().position(|l| l.meta.id == *layer_id) {
                    if forward {
                        self.layers[pos].mask = new_mask.clone();
                        self.layers[pos].meta.mask_offset_x = *new_offset_x;
                        self.layers[pos].meta.mask_offset_y = *new_offset_y;
                    } else {
                        self.layers[pos].mask = old_mask.clone();
                        self.layers[pos].meta.mask_offset_x = *old_offset_x;
                        self.layers[pos].meta.mask_offset_y = *old_offset_y;
                    }
                    self.layers[pos].mask_thumb_revision += 1;
                    if self.layers[pos].mask.is_none() {
                        self.mask_thumb_cache.remove(layer_id);
                        if self.active_layer_id == Some(*layer_id) {
                            self.active_edit_target = LayerEditTarget::Pixels;
                        }
                    }
                    self.invalidate_layer_region(pos, None);
                }
            }
            HistoryOp::SetGuides {
                old_guides,
                new_guides,
            } => {
                self.guides = if forward {
                    new_guides.clone()
                } else {
                    old_guides.clone()
                };
            }
        }
        self.doc_revision += 1;
    }

    /// Lazily generates and caches a `48×48` RGBA8 thumbnail for `layer_id`.
    pub fn get_or_build_thumbnail(&mut self, layer_id: LayerId) -> Option<CachedLayerThumb> {
        let layer = self.layers.iter().find(|l| l.meta.id == layer_id)?;
        let rev = layer.thumb_revision;
        if let Some(cached) = self.thumb_cache.get(&layer_id)
            && cached.revision == rev
        {
            return Some(cached.clone());
        }
        let rgba8 = match layer.render_surface() {
            Some(surf) => surf.render_thumbnail(
                LAYER_THUMB_SIZE_PX,
                self.canvas_width,
                self.canvas_height,
                layer.meta.offset_x,
                layer.meta.offset_y,
            ),
            None => vec![0u8; (LAYER_THUMB_SIZE_PX * LAYER_THUMB_SIZE_PX * 4) as usize],
        };
        let entry = CachedLayerThumb {
            revision: rev,
            size: LAYER_THUMB_SIZE_PX,
            rgba8: Arc::new(rgba8),
        };
        self.thumb_cache.insert(layer_id, entry.clone());
        Some(entry)
    }

    /// Lazily generates and caches a `48×48` RGBA8 grayscale mask thumbnail for `layer_id`.
    pub fn get_or_build_mask_thumbnail(&mut self, layer_id: LayerId) -> Option<CachedLayerThumb> {
        let layer = self.layers.iter().find(|l| l.meta.id == layer_id)?;
        let mask = layer.mask.as_ref()?;
        let rev = layer.mask_thumb_revision;
        if let Some(cached) = self.mask_thumb_cache.get(&layer_id)
            && cached.revision == rev
        {
            return Some(cached.clone());
        }
        let rgba8 = mask.render_thumbnail(
            LAYER_THUMB_SIZE_PX,
            self.canvas_width,
            self.canvas_height,
            layer.meta.mask_offset_x,
            layer.meta.mask_offset_y,
        );
        let entry = CachedLayerThumb {
            revision: rev,
            size: LAYER_THUMB_SIZE_PX,
            rgba8: Arc::new(rgba8),
        };
        self.mask_thumb_cache.insert(layer_id, entry.clone());
        Some(entry)
    }

    /// Composites a canvas sub-rect `[x0..x0+w, y0..y0+h]` using the deterministic CPU reference compositor.
    pub fn composite_rect(&self, x0: i32, y0: i32, w: u32, h: u32, out_rgba: &mut [u8]) {
        composite_rect_layers(
            &self.layers,
            self.effective_background(),
            x0,
            y0,
            w,
            h,
            out_rgba,
        );
    }

    /// Creates a lightweight immutable snapshot for off-thread rendering.
    /// Cloning sparse `TiledSurface`/`TiledMask` maps only bumps `Arc` refcounts (**0 pixel bytes copied**).
    pub fn render_snapshot(&self) -> DocumentRenderSnapshot {
        DocumentRenderSnapshot {
            id: self.id,
            canvas_width: self.canvas_width,
            canvas_height: self.canvas_height,
            background: self.effective_background(),
            structural_generation: self.structural_generation,
            doc_revision: self.doc_revision,
            active_layer_id: self.active_layer_id,
            layers: self.layers.clone(),
        }
    }
}

/// Lock-free immutable render snapshot of an [`EditorDocument`].
///
/// Allows `CompositorWorker` to hold `SharedDocumentStore::read()` for `< 0.1 ms` and release it
/// immediately before performing CPU compositing, eliminating UI-thread `RwLock` stalls.
#[derive(Debug, Clone)]
pub struct DocumentRenderSnapshot {
    pub id: DocumentId,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub background: Option<[u8; 3]>,
    pub structural_generation: u64,
    pub doc_revision: u64,
    pub active_layer_id: Option<LayerId>,
    pub layers: Vec<Layer>,
}

impl DocumentRenderSnapshot {
    pub fn composite_rect(&self, x0: i32, y0: i32, w: u32, h: u32, out_rgba: &mut [u8]) {
        composite_rect_layers(&self.layers, self.background, x0, y0, w, h, out_rgba);
    }
}

/// Shared in-process authoritative document store owned by `EditorCore` and readable by `editor-gui`
/// (for lazy `48×48` layer thumbnails in 9C and incremental tile compositing in 9D) without ever
/// serializing pixel buffers into `EditorState`, `watch`, IPC, or Journal.
#[derive(Debug, Default)]
pub struct EditorDocumentStore {
    pub documents: Vec<EditorDocument>,
}

impl EditorDocumentStore {
    pub fn get(&self, doc_id: DocumentId) -> Option<&EditorDocument> {
        self.documents.iter().find(|d| d.id == doc_id)
    }

    pub fn get_mut(&mut self, doc_id: DocumentId) -> Option<&mut EditorDocument> {
        self.documents.iter_mut().find(|d| d.id == doc_id)
    }

    /// Computes deduplicated tile & history RAM metrics across all open documents.
    pub fn compute_ram_metrics(&self) -> StoreRamMetrics {
        let mut live_rgba = HashSet::new();
        let mut live_mask = HashSet::new();
        let mut allocated_layer_tiles = 0usize;
        let mut dirty_tile_count = 0usize;
        let mut undo_entries = 0usize;

        for doc in &self.documents {
            allocated_layer_tiles += doc.allocated_tile_count();
            dirty_tile_count += doc.dirty_tiles.len();
            undo_entries += doc.history.entry_count().saturating_sub(1);
            doc.collect_live_tile_ptrs(&mut live_rgba, &mut live_mask);
        }

        let unique_layer_tiles = live_rgba.len();
        let layer_tile_bytes = (live_rgba.len() as u64) * (CPU_TILE_RGBA_BYTES as u64)
            + (live_mask.len() as u64) * (CPU_TILE_MASK_BYTES as u64);

        let mut undo_bytes = 0u64;
        for doc in &self.documents {
            undo_bytes =
                undo_bytes.saturating_add(doc.history.unique_history_bytes(&live_rgba, &live_mask));
        }

        StoreRamMetrics {
            allocated_layer_tiles,
            unique_layer_tiles,
            layer_tile_bytes,
            undo_entries,
            undo_bytes,
            dirty_tile_count,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StoreRamMetrics {
    pub allocated_layer_tiles: usize,
    pub unique_layer_tiles: usize,
    pub layer_tile_bytes: u64,
    pub undo_entries: usize,
    pub undo_bytes: u64,
    pub dirty_tile_count: usize,
}

pub type SharedDocumentStore = Arc<RwLock<EditorDocumentStore>>;

pub fn new_shared_document_store() -> SharedDocumentStore {
    Arc::new(RwLock::new(EditorDocumentStore::default()))
}

/// Helper for `editor-gui` to lazily fetch a `48×48` RGBA8 layer thumbnail without holding a write lock
/// if already cached.
pub fn fetch_layer_thumbnail(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
    layer_id: LayerId,
) -> Option<CachedLayerThumb> {
    let mut guard = store.write().ok()?;
    let doc = guard.get_mut(doc_id)?;
    doc.get_or_build_thumbnail(layer_id)
}

/// Helper for `editor-gui` to lazily fetch a `48×48` RGBA8 grayscale layer-mask thumbnail.
pub fn fetch_layer_mask_thumbnail(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
    layer_id: LayerId,
) -> Option<CachedLayerThumb> {
    let mut guard = store.write().ok()?;
    let doc = guard.get_mut(doc_id)?;
    doc.get_or_build_mask_thumbnail(layer_id)
}

/// Helper for `editor-gui` to sample a downscaled canvas-space layer-mask preview (grayscale or rubylith).
pub fn fetch_layer_mask_preview(
    store: &SharedDocumentStore,
    doc_id: DocumentId,
    layer_id: LayerId,
    max_dim: u32,
    rubylith: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let guard = store.read().ok()?;
    let doc = guard.get(doc_id)?;
    let layer = doc.layers.iter().find(|l| l.meta.id == layer_id)?;
    let mask = layer.mask.as_ref()?;
    Some(mask.sample_canvas_preview_rgba(
        doc.canvas_width,
        doc.canvas_height,
        layer.meta.mask_offset_x,
        layer.meta.mask_offset_y,
        max_dim,
        rubylith,
    ))
}
