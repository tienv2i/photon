# Phase 9 — Optimized Tiled Canvas Architecture (`9A`)

## 1. End-to-End Pipeline

```text
Sparse Layer Storage (256×256 CoW)
        │
        ▼
Dirty Tile Tracker (per-document, per-tile revision)
        │
        ▼
Incremental CPU Compositor (worker thread, cancellable, visible-first)
        │
        ▼
CPU Composite Tile Cache (256×256 LRU, keyed by (doc_id, tx, ty, tile_rev))
        │                                 │
        ▼                                 ▼
Overview Pyramid / Base (incremental)   GPU Tile Pool (512×512 Glow, 510+1px guard)
        │                                 │
        └──────────────┬──────────────────┘
                       ▼
           Canvas Presentation (egui/Glow)
                       │
                       ▼
     Crisp Overlays (egui::Painter: Grid, Guides, Rulers, Bounds, Handles)
```

---

## 2. Separation of Concerns: CPU Tiles vs GPU Tiles

| Dimension | CPU Storage & Composite Tiles (`editor-core`) | GPU Texture Tiles (`comp-egui-viewport`) |
|---|---|---|
| Tile Size | **`256 × 256` px** (`256 KiB` RGBA8) | **`512 × 512` px** (`510 × 510` content + `1 px` guard border) |
| Allocation | Sparse `HashMap<TileCoord, Arc<...>>` | Bounded LRU `Glow` texture pool with `glTexSubImage2D` slot recycling |
| Invalidation Key | `(DocumentId, TileCoord, content_revision)` | `(DocumentId, structural_generation, lod, gpu_tx, gpu_ty, tile_content_rev)` |
| Purpose | Fast CoW edits, fine-grained dirty tracking, compact Undo deltas | Minimal draw calls, hardware mipmaps/filtering, seam-free fractional zoom |

**Bridge (`slice_tile(lod, gpu_tx, gpu_ty)`)**:
- When a `512×512` GPU tile at `lod` needs upload, the Editor tile provider maps its `[gpu_tx*510 - 1 .. gpu_tx*510 + 511]` canvas rect to the intersecting `256×256` CPU composite tiles (at most `3×3` CPU tiles at LOD 0), blits them into a `PaddedTileUpload` with clamped `1 px` guard border, and uploads via `TextureHandle::set_partial([0, 0], ...)`.
- **Zero full-canvas composite buffer** is ever allocated on the interactive render path.

---

## 3. Non-Regression Extension of `comp-egui-viewport::TiledViewportPool`

Existing `image-viewer` calls `TiledViewportPool::paint_tiled_image(TiledPaintCtx, slice_tile)` with an immutable `generation: u64`. **This API remains 100% intact.**

For `image-editor`, we add opt-in mutable-tile capabilities to `TiledViewportPool`:

1. **Identity vs Structural vs Per-Tile Revision**:
   - Keep `generation` as the **structural generation** (changes ONLY when switching documents or resizing the canvas).
   - Add per-tile invalidation methods:
     - `invalidate_canvas_rect(&mut self, rect_px: [u32; 4])` — evicts only GPU tiles across affected LODs whose canvas coverage intersects `rect_px`, pushing their `TextureHandle`s to `recycled_handles` for immediate reuse.
     - `update_overview_partial(&mut self, rect_px: [u32; 4], rgba: &[u8], overview_size: [u32; 2])` — updates only the dirty sub-rectangle of `self.overview` via `TextureHandle::set_partial`, avoiding full overview reallocation or full mip-pyramid rebuild.
     - `clear_document(&mut self)` — explicit reset when closing/switching documents.
2. **Eliminating Alpha Double-Compositing (Critical Correctness Rule)**:
   - *Bug to prevent*: Painting a semi-transparent detailed GPU tile on top of a semi-transparent overview texture blends alpha twice (`a + a*(1-a)`), visibly darkening semi-transparent areas.
   - *Solution*:
     - Paint the neutral checkerboard backdrop first across the canvas rect.
     - For each visible GPU tile slot `(tx, ty)` at `active_lod`:
       - If the detailed tile is **resident** in `self.tiles`: paint **ONLY** the detailed tile quad (do **NOT** paint `self.overview` underneath that tile's rect!).
       - If the detailed tile is **pending/missing**: paint the corresponding clipped sub-UV of `self.overview` **only inside that missing tile's rect** as a temporary placeholder until the tile arrives.
     - Result: Every screen pixel receives **at most one** composite alpha draw over the checkerboard — zero double-compositing, zero extra FBO/shader pass.
3. **Zoom Filtering & Pixel Inspection**:
   - Add `filter: TextureFilter` option (`Linear` for `< 4.0x`, `Nearest` at `>= 4.0x` so pixel grid inspection stays razor-sharp, matching `GenerationTextureCache::options_for_scale`).
4. **Inverse Coordinate Mapping**:
   - Add `ViewportTransform::screen_to_image_px(&self, screen_pos: Pos2) -> Vec2` (unclamped, DPI-aware) and `image_to_screen_pos(&self, image_px: Vec2) -> Pos2` in `comp-egui-viewport/src/lib.rs` so Viewer and Editor share exact coordinate math across 100%/125%/150%/200% DPI.

---

## 4. Scheduling, Threading & Idle Behavior

- **UI Thread Budget**: Zero synchronous compositing, zero synchronous image decoding, zero full-canvas conversion on the UI thread.
- **Worker Pipeline (`editor-gui::canvas_worker`)**:
  - Dedicated background compositor worker (or small bounded pool) receiving `CompositeRequest { doc_id, structural_gen, revision, tiles: Vec<TileCoord>, priority_center }`.
  - **Prioritization**: Visible tiles first, ordered by Chebyshev/Euclidean distance from viewport center (`center-out`).
  - **Deduplication**: Coalesces duplicate requests for the same `(doc_id, TileCoord)` keeping only the latest `revision`.
  - **Cancellation & Stale Rejection**: Worker checks `AtomicU64` latest revision before each tile; UI drops any completed tile whose `(doc_id, structural_gen, tile_rev)` is stale.
  - **Bounded Frame Upload**: Max `4` GPU tile uploads (`<= 4 MiB`) and `< 4 ms` upload budget per frame.
  - **Prefetch**: Only 1-tile perimeter around viewport when idle and queue is empty.
- **On-Demand Repaint**:
  - `ctx.request_repaint()` is called ONLY when: user input occurs, pending composite/upload jobs exist, or an overview update is in flight.
  - Stable idle canvas performs **0 repaints/sec** and **0 GPU uploads/sec**.
  - Pan/zoom NEVER increments document revision or triggers CPU recompositing (only queries already-cached CPU tiles / GPU pool).

---

## 5. Input Routing & Overlay Architecture

- **Strict Separation**:
  - `canvas_input.rs` translates `egui::Response` + pointer/wheel/key events into typed viewport camera changes (`Pan`, `ZoomAtCursor`, `Fit`, `Zoom100`) or tool gestures (`MoveLayerPreview`/`Commit`, `DragGuide`).
  - `canvas_render.rs` is pure presentation from `(ViewportTransform, TiledViewportPool, OverlayState)`.
- **Overlays (`egui::Painter` — Never Through Image AA)**:
  - Drawn after canvas tiles in screen coordinates using `ViewportTransform::image_to_screen_pos`:
    - Pixel/subdivision Grid (optional toggle)
    - Horizontal & vertical Guides + drag-from-ruler preview
    - Rulers (`20 px` top & left bars with live cursor tick)
    - Active layer bounding box & future hook slots for Selection marching ants, Brush cursor, Transform handles, Vector handles.

---

## 6. Editor Diagnostics Contract (`fw-observe` / CLI / IPC / MCP)

Exposed via `EditorStateSnapshot.diagnostics` and `photon-image-editorctl diagnostics`:

| Field | Type | Description |
|---|---|---|
| `document_id` / `document_revision` | `Option<u64>` / `u64` | Active document identity & revision |
| `layer_count` / `active_layer_id` | `usize` / `Option<u64>` | Layer stack summary |
| `dirty_tile_count` | `usize` | Tiles awaiting recomposite |
| `composite_tiles_computed` | `u64` | Cumulative CPU tiles composited |
| `cpu_cache_hits` / `cpu_cache_misses` | `u64` / `u64` | CPU composite LRU counters |
| `gpu_uploads` / `gpu_uploaded_bytes` | `u64` / `u64` | Cumulative GPU tile uploads & bytes |
| `cpu_cache_bytes` / `estimated_gpu_bytes` | `u64` / `u64` | Live cache memory footprint |
| `layer_storage_bytes` / `undo_history_bytes` | `u64` / `u64` | Sparse tile & history memory footprint |
| `pending_jobs` / `cancelled_stale_jobs` | `usize` / `u64` | Worker queue & cancellation telemetry |
| `frame_time_ms_p50` / `p95` / `p99` | `f32` | Rolling frame-time percentiles |
