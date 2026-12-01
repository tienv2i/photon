# Phase 9 — Layer & Document Model Specification (`9A`)

## 1. Core Ownership & Architectural Invariants

1. **Single Authoritative Owner**: `editor-core` (driven by L1 `fw-runtime::CoreRuntime`) owns all open documents, layer stacks, pixel tiles, undo/redo history, and dirty-tile state.
2. **Typed Mutations Only**: Every state change enters via `Envelope<EditorCommand>` -> `EditorCore::handle_command`. GUI (`editor-gui`) holds only ephemeral UI state (hovered node, active drag delta preview, slider drag-in-progress, pan/zoom viewport camera).
3. **Zero Pixel Payloads in Snapshots / Journal / IPC**:
   - `EditorStateSnapshot` sent over `watch` / IPC / MCP carries lightweight metadata only (`DocumentSummary`, `LayerSummary`, `HistorySummary`, `EditorDiagnostics`), never raw RGBA buffers.
   - Journal records deterministic commands + lightweight content hashes/paths; pixel data flows via internal in-process `Arc<TileSurface>` / tile-provider handles with explicit generation/revision lifecycle.
4. **Gesture Coalescing**: Continuous drags (layer move, opacity scrub) emit transient preview commands or local GUI preview and commit **exactly one** history entry on pointer release (`CommitLayerMove`, `CommitLayerOpacity`).

---

## 2. Stable Identifiers & Document Model

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct DocumentId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct LayerId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct TileCoord {
    pub tx: i32, // Signed: supports layers positioned at negative offsets
    pub ty: i32,
}
```

- `EditorSession` holds `documents: Vec<EditorDocument>`, `active_document_id: Option<DocumentId>`, monotonic `next_doc_id: u64`.
- Each `EditorDocument` holds:
  - `id: DocumentId`
  - `title: String`, `source_path: Option<PathBuf>`, `save_path: Option<PathBuf>`
  - `canvas_width: u32`, `canvas_height: u32`
  - `background: Option<[u8; 3]>` (`None` = transparent checkerboard)
  - `structural_generation: u64` (increments ONLY on canvas resize / document switch / format reset)
  - `revision: u64` (increments on any committed mutation)
  - `layers: Vec<Layer>` (**bottom-to-top**: index `0` is bottommost, `layers.len() - 1` is topmost — matches legacy `photon-image`)
  - `active_layer_id: Option<LayerId>`
  - `selected_layer_ids: Vec<LayerId>` (multi-selection)
  - `next_layer_id: u64`
  - `history: DocumentHistory` (bounded RAM + step budget)
  - `dirty_tiles: DirtyTileTracker` (tracks dirty canvas tile coords per document revision)
  - `saved_revision: Option<u64>` (for `is_modified()`)

---

## 3. Extensible `Layer` & `LayerContent`

Separating metadata from pixel storage guarantees metadata-only edits (`Rename`, `SetLocked`, `SetAlphaLock`) cost **0 pixel allocations** and **0 tile recomposites**.

```rust
pub struct LayerMetadata {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub alpha_lock: bool,
    pub opacity: f32,          // clamped 0.0..=1.0
    pub blend_mode: BlendMode,
    pub offset_x: i32,         // signed layer origin in canvas pixels
    pub offset_y: i32,
    pub clipped_to_below: bool,
    pub mask_enabled: bool,
    pub mask_linked: bool,
    pub mask_offset_x: i32,
    pub mask_offset_y: i32,
}

pub enum LayerContent {
    Raster(TiledSurface),
    // Future-ready variants (not constructible in Phase 9 UI, cleanly typed for extensibility):
    VectorPlaceholder,
    TextPlaceholder,
    GroupPlaceholder,
    AdjustmentPlaceholder,
}

pub struct Layer {
    pub meta: LayerMetadata,
    pub content: LayerContent,
    pub mask: Option<TiledMask>, // Sparse 256x256 8-bit alpha mask (255 = revealed, 0 = hidden)
}
```

---

## 4. Sparse CoW `TiledSurface` (`256×256` CPU Storage)

- **Tile Size**: `CPU_TILE_SIZE = 256` px (`256 × 256 × 4 = 256 KiB` straight RGBA8).
- **Storage**: `HashMap<TileCoord, TileEntry>` where `TileEntry { data: Arc<[u8; 256 * 256 * 4]>, revision: u64 }` (or `Arc<Vec<u8>>` exact `256*256*4` fixed-size tile buffer so arbitrary signed layer bounds never need edge-size reallocation when layers move!).
- **Sparse Invariant**:
  - Empty/transparent layers store `tiles.is_empty()` (**0 bytes** allocated regardless of canvas size, even on `16,384 × 16,384` canvas).
  - Any tile whose alpha channel is all `0` after mutation is automatically removed from the map.
- **Copy-on-Write (CoW)**:
  - `DuplicateLayer` clones `HashMap<TileCoord, TileEntry>` via `Arc::clone` — **O(allocated_tiles) pointer bumps, 0 pixel bytes copied**.
  - Writing to a tile uses `Arc::make_mut`, copying only the mutated `256 KiB` tile when refcount > 1.
- **Signed Bounds & Checked Arithmetic**:
  - All canvas-to-layer coordinate transforms use `i64` / `checked_add` / `checked_sub` + `div_euclid(256)` / `rem_euclid(256)` so negative `offset_x`/`offset_y` never overflow or panic.
- **Sparse `TiledMask`**:
  - Identical `256×256` tile grid (`64 KiB` per tile) with `default_value: u8` (`255` = Reveal All, `0` = Hide All) so creating a Reveal-All or Hide-All mask allocates **0 bytes** until painted/modified.

---

## 5. Compositing Semantics (Deterministic CPU Reference)

Matches legacy `photon-image/src/layer.rs` (W3C Compositing & Blending Level 1, **Straight / Unpremultiplied RGBA8**):

- **Blend Modes (7)**: `Normal`, `Multiply`, `Screen`, `Overlay`, `Darken`, `Lighten`, `Difference`:
  - `Normal`: `src`
  - `Multiply`: `dst * src`
  - `Screen`: `1.0 - (1.0 - dst) * (1.0 - src)`
  - `Overlay`: `if dst < 0.5 { 2.0 * dst * src } else { 1.0 - 2.0 * (1.0 - dst) * (1.0 - src) }`
  - `Darken`: `dst.min(src)`
  - `Lighten`: `dst.max(src)`
  - `Difference`: `(dst - src).abs()`
- **Per-Pixel Formula** (for each pixel in dirty canvas tile `T`):
  1. Start `dst` with `background` `[r, g, b, 255]` if set, else `[0, 0, 0, 0]`.
  2. Iterate layers bottom-to-top (`0..layers.len()`):
     - Skip if `!visible` or `opacity <= 1e-5` or layer's allocated tile bounds do not intersect tile `T`.
     - Sample layer pixel at `(cx - offset_x, cy - offset_y)` (outside allocated tiles -> `[0,0,0,0]`).
     - If `mask_enabled` and `mask.is_some()`, multiply `mask_factor = mask_val / 255.0`.
     - `sa = (sp.a / 255.0) * opacity * mask_factor`.
     - If `clipped_to_below`: locate nearest preceding `!clipped_to_below && visible && opacity > 1e-4` base layer; multiply `sa` by base layer's pixel alpha at `(cx, cy)` (matching legacy `clipping_mask_clips_top_layer_to_base_alpha`).
     - If `sa <= 1e-5`, skip pixel.
     - Fast path: if `da <= 1e-5 && blend_mode == Normal`, write `[sp.r, sp.g, sp.b, round(sa * 255.0)]`.
     - General W3C straight alpha:
       - `out_a = sa + da * (1.0 - sa)`
       - `c_eff = (1.0 - da) * src_c + da * blend(mode, dst_c, src_c)`
       - `out_c = (sa * c_eff + (1.0 - sa) * da * dst_c) / out_a`
- **Deterministic & Headless-Safe**: Pure Rust integer/f32 arithmetic with zero GPU dependency; identical output in `editor-headless`, unit/golden tests, and `editor-gui`.

---

## 6. Dependency Invalidation Rules

| Operation | Dirty Canvas Region |
|---|---|
| `Rename`, `SetLocked`, `SetAlphaLock`, `SelectLayer` | **None (0 tiles invalidated, 0 recomposites)** |
| `SetVisibility`, `SetOpacity`, `SetBlendMode`, `ToggleMaskEnabled`, `ToggleClippingMask` | Layer's allocated tile bounding box intersected with canvas (plus clipped children if layer is a clip base) |
| `MoveLayer { old_offset, new_offset }` | `union(old_layer_bounds, new_layer_bounds)` intersected with canvas (plus clipped children if clip base) |
| `AddEmptyLayer` | **None** (0 allocated tiles -> 0 visual change) |
| `ImportLayer` / `DeleteLayer` / `DuplicateLayer` | Layer's allocated tile bounds intersected with canvas |
| `ReorderLayer` | `union(bounds of moved layer, bounds of crossed layers)` intersected with canvas |
| `SetCanvasBackground` | All canvas tiles |

---

## 7. Undo/Redo Transaction & Memory Budgets

- **Transaction Model**: Each committed operation stores a compact inverse/forward `HistoryEntry`:
  - `MetadataDelta` (rename, opacity, visibility, blend mode, offset, lock, reorder, selection) -> ~100 bytes.
  - `LayerStructuralDelta` (add/delete/duplicate layer with CoW `Arc` tile map) -> 0 duplicate pixel bytes for untouched tiles.
  - `TilePixelDelta` (`Vec<(LayerId, TileCoord, Option<TileEntry>, Option<TileEntry>)>`) -> stores only mutated `256 KiB` tiles.
- **Budgets (Separated & Enforced)**:
  1. **Layer Tile Storage Budget**: configurable (default `1024 MiB`), checked before importing huge dense images (`RamBudgetExceeded` error cleanly reported — never silently downscaled or OOM).
  2. **Undo/Redo History Budget**: `max_steps = 64`, `max_bytes = 256 MiB` (deduplicating shared `Arc` tile pointers when measuring unique history bytes; evicts oldest steps deterministically while keeping at least 1 step if within hard cap).
  3. **CPU Composite Tile Cache**: configurable LRU (default `256 MiB`, ~1,024 composite tiles).
  4. **Overview / LOD Cache**: bounded (max `1024×1024×4 = 4 MiB` per active document).
  5. **GPU Tile Pool**: bounded VRAM budget in `comp-egui-viewport` (default `256 MiB` / 256 `512×512` slots).
  6. **Layer Thumbnail Cache**: `48×48` RGBA8 per layer (`9 KiB`/layer), regenerated lazily only for layers whose content revision changed.
  7. **In-Flight Worker Queue**: bounded channel (max `32` pending composite jobs), stale jobs cancelled via atomic revision/generation tokens.

---

## 8. File Persistence & Safe Export

- **New Document**: Creates empty canvas with 1 empty transparent Raster layer (0 tile allocations) and optional opaque background.
- **Open Image**: Uses `comp-image` (all supported formats) + `ora` multi-layer loader + `psd` layer-stack loader (`decode_psd_stack`). Rejects images exceeding document RAM budget with explicit structured error (no fake full-res editing on streamed overview).
- **Import Layer**: Decodes image into sparse `TiledSurface` and inserts above active layer.
- **Save / Save As**:
  - Multi-layer documents default to **`.ora` (OpenRaster)** round-trip (preserves layer names, order, `x`/`y` offsets, `visibility`, `opacity`, `composite-op` blend modes, plus `mergedimage.png` and `Thumbnails/thumbnail.png`).
  - **No silent flatten**: Saving a multi-layer or masked document to a flat format (`.png`, `.jpg`, `.webp`, `.tiff`, `.bmp`, `.qoi`) requires explicit user confirmation (`Export` dialog or warning banner detailing unsupported features: layers/masks/clipping).
- **Atomic Write**: Writes to sibling `.tmp` file, flushes + `sync_all`, creates optional `.bak` backup, and atomically renames over target. Never corrupts or unexpectedly overwrites source files.
