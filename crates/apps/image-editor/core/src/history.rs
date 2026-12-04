//! Metadata-transaction + sparse tile-delta Undo/Redo history engine with RAM & step budgets
//! and continuous-gesture coalescing.

use std::collections::HashSet;

use editor_protocol::{BlendMode, HistoryEntrySummary, LayerId};

use crate::document::{Layer, LayerContent};
use crate::selection::SelectionMask;
use crate::tile::{
    CPU_TILE_MASK_BYTES, CPU_TILE_RGBA_BYTES, MaskTileEntry, TileCoord, TileEntry, TiledMask,
};

#[derive(Debug, Clone)]
pub enum HistoryOp {
    AddLayer {
        index: usize,
        layer: Layer,
        prev_active: Option<LayerId>,
        prev_selected: Vec<LayerId>,
    },
    AddLayers {
        index: usize,
        layers: Vec<Layer>,
        prev_active: Option<LayerId>,
        prev_selected: Vec<LayerId>,
    },
    DeleteLayer {
        index: usize,
        layer: Layer,
        prev_active: Option<LayerId>,
        prev_selected: Vec<LayerId>,
        next_active: Option<LayerId>,
        next_selected: Vec<LayerId>,
    },
    RenameLayer {
        layer_id: LayerId,
        old_name: String,
        new_name: String,
    },
    ReorderLayer {
        layer_id: LayerId,
        old_index: usize,
        new_index: usize,
    },
    SetVisibility {
        layer_id: LayerId,
        old: bool,
        new: bool,
    },
    SetLocked {
        layer_id: LayerId,
        old: bool,
        new: bool,
    },
    SetAlphaLock {
        layer_id: LayerId,
        old: bool,
        new: bool,
    },
    SetOpacity {
        layer_id: LayerId,
        old: f32,
        new: f32,
    },
    SetProperties {
        layer_id: LayerId,
        old: Option<editor_protocol::LayerProperties>,
        new: Option<editor_protocol::LayerProperties>,
    },
    SetLayerParent {
        layer_id: LayerId,
        old_parent: Option<LayerId>,
        new_parent: Option<LayerId>,
    },
    SetBlendMode {
        layer_id: LayerId,
        old: BlendMode,
        new: BlendMode,
    },
    MoveLayer {
        layer_id: LayerId,
        old_x: i32,
        old_y: i32,
        new_x: i32,
        new_y: i32,
    },
    SetLayerMask {
        layer_id: LayerId,
        old_mask: Option<TiledMask>,
        new_mask: Option<TiledMask>,
        old_enabled: bool,
        new_enabled: bool,
    },
    SetMaskEnabled {
        layer_id: LayerId,
        old: bool,
        new: bool,
    },
    SetMaskLinked {
        layer_id: LayerId,
        old: bool,
        new: bool,
    },
    MoveLayerMask {
        layer_id: LayerId,
        old_x: i32,
        old_y: i32,
        new_x: i32,
        new_y: i32,
    },
    SetLayersVisibility {
        changes: Vec<(LayerId, bool, bool)>,
    },
    SetClipped {
        layer_id: LayerId,
        old: bool,
        new: bool,
    },
    TilePixelDelta {
        layer_id: LayerId,
        tiles: Vec<(TileCoord, Option<TileEntry>, Option<TileEntry>)>,
    },
    TileMaskDelta {
        layer_id: LayerId,
        tiles: Vec<(TileCoord, Option<MaskTileEntry>, Option<MaskTileEntry>)>,
    },
    SetCanvasBackground {
        old_color: Option<[u8; 3]>,
        old_visible: bool,
        new_color: Option<[u8; 3]>,
        new_visible: bool,
    },
    ResizeCanvas {
        old_width: u32,
        old_height: u32,
        new_width: u32,
        new_height: u32,
    },
    ReplaceLayerSurface {
        layer_id: LayerId,
        old_surface: crate::tile::TiledSurface,
        old_offset_x: i32,
        old_offset_y: i32,
        new_surface: crate::tile::TiledSurface,
        new_offset_x: i32,
        new_offset_y: i32,
    },
    /// Replaces a layer's full `LayerContent` (e.g. Vector edits, RasterizeLayer, Vector transforms).
    ReplaceLayerContent {
        layer_id: LayerId,
        old_content: LayerContent,
        old_offset_x: i32,
        old_offset_y: i32,
        new_content: LayerContent,
        new_offset_x: i32,
        new_offset_y: i32,
    },
    ReplaceLayerMask {
        layer_id: LayerId,
        old_mask: Option<TiledMask>,
        new_mask: Option<TiledMask>,
        old_offset_x: i32,
        old_offset_y: i32,
        new_offset_x: i32,
        new_offset_y: i32,
    },
    SetGuides {
        old_guides: Vec<editor_protocol::Guide>,
        new_guides: Vec<editor_protocol::Guide>,
    },
    /// Selection change (`None` = no selection). Cheap: masks share CoW tiles.
    SetSelection {
        old: Option<SelectionMask>,
        new: Option<SelectionMask>,
    },
    /// Several ops applied/undone as one Undo step (e.g. Layer via Cut).
    Batch(Vec<HistoryOp>),
    /// Atomic canvas crop: canvas size, layer/mask offsets (`+shift`), guides and selection.
    CropDocument {
        old_width: u32,
        old_height: u32,
        new_width: u32,
        new_height: u32,
        shift_x: i32,
        shift_y: i32,
        old_guides: Vec<editor_protocol::Guide>,
        new_guides: Vec<editor_protocol::Guide>,
        old_selection: Option<SelectionMask>,
    },
}

impl HistoryOp {
    pub fn approx_bytes(&self) -> usize {
        match self {
            Self::AddLayer { layer, .. } | Self::DeleteLayer { layer, .. } => {
                let rgba_b = layer.tile_count() * CPU_TILE_RGBA_BYTES;
                let mask_b = layer
                    .mask
                    .as_ref()
                    .map(|m| m.tile_count() * CPU_TILE_MASK_BYTES)
                    .unwrap_or(0);
                128 + rgba_b + mask_b
            }
            Self::AddLayers { layers, .. } => {
                let mut total = 128usize;
                for layer in layers {
                    total = total.saturating_add(layer.tile_count() * CPU_TILE_RGBA_BYTES);
                    if let Some(m) = &layer.mask {
                        total = total.saturating_add(m.tile_count() * CPU_TILE_MASK_BYTES);
                    }
                }
                total
            }
            Self::SetLayerMask {
                old_mask, new_mask, ..
            } => {
                let a = old_mask
                    .as_ref()
                    .map(|m| m.tile_count() * CPU_TILE_MASK_BYTES)
                    .unwrap_or(0);
                let b = new_mask
                    .as_ref()
                    .map(|m| m.tile_count() * CPU_TILE_MASK_BYTES)
                    .unwrap_or(0);
                96 + a + b
            }
            Self::TilePixelDelta { tiles, .. } => {
                let mut total = 64;
                for (_, before, after) in tiles {
                    if before.is_some() {
                        total += CPU_TILE_RGBA_BYTES;
                    }
                    if after.is_some() {
                        total += CPU_TILE_RGBA_BYTES;
                    }
                }
                total
            }
            Self::TileMaskDelta { tiles, .. } => {
                let mut total = 64;
                for (_, before, after) in tiles {
                    if before.is_some() {
                        total += CPU_TILE_MASK_BYTES;
                    }
                    if after.is_some() {
                        total += CPU_TILE_MASK_BYTES;
                    }
                }
                total
            }
            Self::ReplaceLayerSurface {
                old_surface,
                new_surface,
                ..
            } => 96 + (old_surface.tile_count() + new_surface.tile_count()) * CPU_TILE_RGBA_BYTES,
            Self::ReplaceLayerContent {
                old_content,
                new_content,
                ..
            } => {
                let a = old_content
                    .render_surface()
                    .map_or(0, |s| s.tile_count() * CPU_TILE_RGBA_BYTES);
                let b = new_content
                    .render_surface()
                    .map_or(0, |s| s.tile_count() * CPU_TILE_RGBA_BYTES);
                128 + a + b
            }
            Self::ReplaceLayerMask {
                old_mask, new_mask, ..
            } => {
                let a = old_mask
                    .as_ref()
                    .map_or(0, |m| m.tile_count() * CPU_TILE_MASK_BYTES);
                let b = new_mask
                    .as_ref()
                    .map_or(0, |m| m.tile_count() * CPU_TILE_MASK_BYTES);
                96 + a + b
            }
            Self::SetGuides {
                old_guides,
                new_guides,
            } => 64 + (old_guides.len() + new_guides.len()) * 32,
            Self::SetSelection { old, new } => {
                let n = |m: &Option<SelectionMask>| {
                    m.as_ref()
                        .map_or(0, |m| m.tile_count() * CPU_TILE_MASK_BYTES)
                };
                96 + n(old) + n(new)
            }
            Self::Batch(ops) => 64 + ops.iter().map(Self::approx_bytes).sum::<usize>(),
            Self::CropDocument {
                old_selection,
                old_guides,
                new_guides,
                ..
            } => {
                160 + (old_guides.len() + new_guides.len()) * 32
                    + old_selection
                        .as_ref()
                        .map_or(0, |m| m.tile_count() * CPU_TILE_MASK_BYTES)
            }
            Self::SetLayersVisibility { changes } => 64 + changes.len() * 16,
            _ => 128,
        }
    }

    pub fn collect_unique_tile_bytes(
        &self,
        seen_rgba: &mut HashSet<usize>,
        seen_mask: &mut HashSet<usize>,
    ) -> u64 {
        let mut bytes = 0u64;
        match self {
            Self::AddLayer { layer, .. } | Self::DeleteLayer { layer, .. } => {
                if let Some(surf) = layer.render_surface() {
                    for e in surf.tiles().values() {
                        if seen_rgba.insert(e.ptr_id()) {
                            bytes += CPU_TILE_RGBA_BYTES as u64;
                        }
                    }
                }
                if let Some(mask) = &layer.mask {
                    let mut tmp = HashSet::new();
                    mask.collect_unique_ptrs(&mut tmp);
                    for p in tmp {
                        if seen_mask.insert(p) {
                            bytes += CPU_TILE_MASK_BYTES as u64;
                        }
                    }
                }
            }
            Self::AddLayers { layers, .. } => {
                for layer in layers {
                    if let Some(surf) = layer.raster_surface() {
                        for e in surf.tiles().values() {
                            if seen_rgba.insert(e.ptr_id()) {
                                bytes += CPU_TILE_RGBA_BYTES as u64;
                            }
                        }
                    }
                    if let Some(mask) = &layer.mask {
                        let mut tmp = HashSet::new();
                        mask.collect_unique_ptrs(&mut tmp);
                        for p in tmp {
                            if seen_mask.insert(p) {
                                bytes += CPU_TILE_MASK_BYTES as u64;
                            }
                        }
                    }
                }
            }
            Self::SetLayerMask {
                old_mask, new_mask, ..
            } => {
                for m in [old_mask.as_ref(), new_mask.as_ref()].into_iter().flatten() {
                    let mut tmp = HashSet::new();
                    m.collect_unique_ptrs(&mut tmp);
                    for p in tmp {
                        if seen_mask.insert(p) {
                            bytes += CPU_TILE_MASK_BYTES as u64;
                        }
                    }
                }
            }
            Self::TilePixelDelta { tiles, .. } => {
                for (_, before, after) in tiles {
                    for e in [before.as_ref(), after.as_ref()].into_iter().flatten() {
                        if seen_rgba.insert(e.ptr_id()) {
                            bytes += CPU_TILE_RGBA_BYTES as u64;
                        }
                    }
                }
            }
            Self::TileMaskDelta { tiles, .. } => {
                for (_, before, after) in tiles {
                    for e in [before.as_ref(), after.as_ref()].into_iter().flatten() {
                        if seen_mask.insert(e.ptr_id()) {
                            bytes += CPU_TILE_MASK_BYTES as u64;
                        }
                    }
                }
            }
            Self::ReplaceLayerSurface {
                old_surface,
                new_surface,
                ..
            } => {
                for surf in [old_surface, new_surface] {
                    for e in surf.tiles().values() {
                        if seen_rgba.insert(e.ptr_id()) {
                            bytes += CPU_TILE_RGBA_BYTES as u64;
                        }
                    }
                }
            }
            Self::ReplaceLayerContent {
                old_content,
                new_content,
                ..
            } => {
                for surf in [old_content.render_surface(), new_content.render_surface()]
                    .into_iter()
                    .flatten()
                {
                    for e in surf.tiles().values() {
                        if seen_rgba.insert(e.ptr_id()) {
                            bytes += CPU_TILE_RGBA_BYTES as u64;
                        }
                    }
                }
            }
            Self::ReplaceLayerMask {
                old_mask, new_mask, ..
            } => {
                bytes += 96;
                for m in [old_mask.as_ref(), new_mask.as_ref()].into_iter().flatten() {
                    let mut tmp = HashSet::new();
                    m.collect_unique_ptrs(&mut tmp);
                    for p in tmp {
                        if seen_mask.insert(p) {
                            bytes += CPU_TILE_MASK_BYTES as u64;
                        }
                    }
                }
            }
            Self::SetGuides {
                old_guides,
                new_guides,
            } => {
                bytes += 64 + ((old_guides.len() + new_guides.len()) * 32) as u64;
            }
            Self::SetSelection { old, new } => {
                bytes += 96;
                for m in [old.as_ref(), new.as_ref()].into_iter().flatten() {
                    let mut tmp = HashSet::new();
                    m.mask().collect_unique_ptrs(&mut tmp);
                    for p in tmp {
                        if seen_mask.insert(p) {
                            bytes += CPU_TILE_MASK_BYTES as u64;
                        }
                    }
                }
            }
            Self::CropDocument { old_selection, .. } => {
                bytes += 160;
                if let Some(m) = old_selection {
                    let mut tmp = HashSet::new();
                    m.mask().collect_unique_ptrs(&mut tmp);
                    for p in tmp {
                        if seen_mask.insert(p) {
                            bytes += CPU_TILE_MASK_BYTES as u64;
                        }
                    }
                }
            }
            Self::Batch(ops) => {
                bytes += 64;
                for op in ops {
                    bytes += op.collect_unique_tile_bytes(seen_rgba, seen_mask);
                }
            }
            _ => {
                bytes += 128;
            }
        }
        bytes
    }
}

#[derive(Debug, Clone)]
pub struct HistoryRecord {
    pub label: String,
    pub op: HistoryOp,
    pub approx_bytes: usize,
    pub gesture_key: Option<String>,
}

impl HistoryRecord {
    pub fn new(label: impl Into<String>, op: HistoryOp, gesture_key: Option<String>) -> Self {
        let approx_bytes = op.approx_bytes();
        Self {
            label: label.into(),
            op,
            approx_bytes,
            gesture_key,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DocumentHistory {
    base_label: String,
    records: Vec<HistoryRecord>,
    /// `0` = initial document state, `k` = `records[0..k]` applied.
    cursor: usize,
    max_steps: usize,
    max_bytes: u64,
}

impl DocumentHistory {
    pub fn new(base_label: impl Into<String>, max_steps: usize, max_bytes: u64) -> Self {
        Self {
            base_label: base_label.into(),
            records: Vec::new(),
            cursor: 0,
            max_steps: max_steps.max(1),
            max_bytes: max_bytes.max(1024 * 1024),
        }
    }

    pub fn set_budgets(&mut self, max_steps: usize, max_bytes: u64) {
        self.max_steps = max_steps.max(1);
        self.max_bytes = max_bytes.max(1024 * 1024);
        self.evict_over_budget(&HashSet::new(), &HashSet::new());
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn entry_count(&self) -> usize {
        self.records.len() + 1
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.records.len()
    }

    /// Pushes a committed operation, coalescing consecutive operations sharing the same `gesture_key`,
    /// then enforces `max_steps` and `max_bytes` via deterministic FIFO eviction of oldest entries.
    pub fn push(
        &mut self,
        record: HistoryRecord,
        live_rgba_ptrs: &HashSet<usize>,
        live_mask_ptrs: &HashSet<usize>,
    ) {
        // Truncate redo tail when branching history
        if self.cursor < self.records.len() {
            self.records.truncate(self.cursor);
        }

        // Gesture coalescing: merge consecutive MoveLayer / SetOpacity with matching gesture_key
        if let Some(ref key) = record.gesture_key
            && let Some(last) = self.records.last_mut()
            && last.gesture_key.as_deref() == Some(key.as_str())
        {
            let coalesced = match (&mut last.op, &record.op) {
                (
                    HistoryOp::MoveLayer {
                        layer_id: lid_a,
                        new_x: nx_a,
                        new_y: ny_a,
                        ..
                    },
                    HistoryOp::MoveLayer {
                        layer_id: lid_b,
                        new_x: nx_b,
                        new_y: ny_b,
                        ..
                    },
                ) if lid_a == lid_b => {
                    *nx_a = *nx_b;
                    *ny_a = *ny_b;
                    true
                }
                (
                    HistoryOp::ReplaceLayerContent {
                        layer_id: lid_a,
                        new_content: nc_a,
                        new_offset_x: nx_a,
                        new_offset_y: ny_a,
                        ..
                    },
                    HistoryOp::ReplaceLayerContent {
                        layer_id: lid_b,
                        new_content: nc_b,
                        new_offset_x: nx_b,
                        new_offset_y: ny_b,
                        ..
                    },
                ) if lid_a == lid_b => {
                    *nc_a = nc_b.clone();
                    *nx_a = *nx_b;
                    *ny_a = *ny_b;
                    true
                }
                (
                    HistoryOp::MoveLayerMask {
                        layer_id: lid_a,
                        new_x: nx_a,
                        new_y: ny_a,
                        ..
                    },
                    HistoryOp::MoveLayerMask {
                        layer_id: lid_b,
                        new_x: nx_b,
                        new_y: ny_b,
                        ..
                    },
                ) if lid_a == lid_b => {
                    *nx_a = *nx_b;
                    *ny_a = *ny_b;
                    true
                }
                (
                    HistoryOp::SetOpacity {
                        layer_id: lid_a,
                        new: new_a,
                        ..
                    },
                    HistoryOp::SetOpacity {
                        layer_id: lid_b,
                        new: new_b,
                        ..
                    },
                ) if lid_a == lid_b => {
                    *new_a = *new_b;
                    true
                }
                (
                    HistoryOp::SetProperties {
                        layer_id: lid_a,
                        new: new_a,
                        ..
                    },
                    HistoryOp::SetProperties {
                        layer_id: lid_b,
                        new: new_b,
                        ..
                    },
                ) if lid_a == lid_b => {
                    *new_a = new_b.clone();
                    true
                }
                (HistoryOp::Batch(previous), HistoryOp::Batch(next))
                    if last.label == "Move Path Nodes" && record.label == last.label =>
                {
                    for update in next {
                        let HistoryOp::ReplaceLayerContent {
                            layer_id,
                            new_content,
                            ..
                        } = update
                        else {
                            unreachable!("path edits replace vector layer content");
                        };
                        if let Some(HistoryOp::ReplaceLayerContent { new_content: content, .. }) =
                            previous.iter_mut().find(|op| matches!(op,
                                HistoryOp::ReplaceLayerContent { layer_id: id, .. } if id == layer_id
                            ))
                        {
                            *content = new_content.clone();
                        } else {
                            previous.push(update.clone());
                        }
                    }
                    last.approx_bytes = last.op.approx_bytes();
                    true
                }
                (HistoryOp::Batch(_), HistoryOp::Batch(_))
                | (HistoryOp::SetSelection { .. }, HistoryOp::SetSelection { .. }) => {
                    // Floating selection move builds each update directly from the gesture's
                    // initial base_surface & base_selection, so replacing the op preserves the
                    // exact before->after delta for 1-step Undo/Redo.
                    last.op = record.op.clone();
                    last.approx_bytes = record.approx_bytes;
                    true
                }
                _ => false,
            };
            if coalesced {
                last.label = record.label;
                return;
            }
        }

        self.records.push(record);
        self.cursor = self.records.len();
        self.evict_over_budget(live_rgba_ptrs, live_mask_ptrs);
    }

    fn evict_over_budget(
        &mut self,
        live_rgba_ptrs: &HashSet<usize>,
        live_mask_ptrs: &HashSet<usize>,
    ) {
        while self.records.len() > self.max_steps {
            self.records.remove(0);
            self.cursor = self.cursor.saturating_sub(1);
        }
        // Evict oldest records while unique history bytes exceed max_bytes (keep at least 1 record if possible)
        while self.records.len() > 1
            && self.unique_history_bytes(live_rgba_ptrs, live_mask_ptrs) > self.max_bytes
        {
            self.records.remove(0);
            self.cursor = self.cursor.saturating_sub(1);
        }
    }

    /// Computes unique RAM bytes held exclusively by history records (not shared with live layers).
    pub fn unique_history_bytes(
        &self,
        live_rgba_ptrs: &HashSet<usize>,
        live_mask_ptrs: &HashSet<usize>,
    ) -> u64 {
        let mut seen_rgba = live_rgba_ptrs.clone();
        let mut seen_mask = live_mask_ptrs.clone();
        let mut total = 0u64;
        for rec in &self.records {
            total = total.saturating_add(
                rec.op
                    .collect_unique_tile_bytes(&mut seen_rgba, &mut seen_mask),
            );
        }
        total
    }

    /// Pops one step back and returns the record to invert.
    pub fn step_undo(&mut self) -> Option<HistoryRecord> {
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        self.records.get(self.cursor).cloned()
    }

    /// Steps one step forward and returns the record to re-apply.
    pub fn step_redo(&mut self) -> Option<HistoryRecord> {
        if self.cursor >= self.records.len() {
            return None;
        }
        let rec = self.records.get(self.cursor).cloned();
        self.cursor += 1;
        rec
    }

    pub fn summaries(&self) -> Vec<HistoryEntrySummary> {
        let mut out = Vec::with_capacity(self.records.len() + 1);
        out.push(HistoryEntrySummary {
            index: 0,
            label: self.base_label.clone(),
            approx_bytes: 0,
            is_current: self.cursor == 0,
        });
        for (i, rec) in self.records.iter().enumerate() {
            let idx = i + 1;
            out.push(HistoryEntrySummary {
                index: idx,
                label: rec.label.clone(),
                approx_bytes: rec.approx_bytes,
                is_current: self.cursor == idx,
            });
        }
        out
    }
}
