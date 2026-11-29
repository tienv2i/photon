# Phase 9 — Migration Mapping & Baseline Audit (`9A`)

## 1. Repository Audit Metadata

| Repository | Path | Branch | Commit SHA | Working Tree Note |
|---|---|---|---|---|
| **Photon Framework** (target) | `/home/huynhat/Projects/photon-framework` | `main` | `295c2f260570b13996486acf9faebd6e19c6ee75` | `0.1.5-dev`, 25 crates (`8` L1, `5` L2, `12` L3); existing local uncommitted edits in Viewer/Browser/sidebar untouched |
| **Photon Legacy** (read-only) | `/home/huynhat/Projects/photon` | `main` | `8422969dab4ec73d9a2a9b1e618b84dafb8b1d31` | Read-only audit; **zero modifications** permitted |

---

## 2. Legacy Crate-by-Crate Migration Mapping (~44,593 LOC Audited)

Classification key:
- **REUSE**: Already superseded by or directly reusable from `photon-framework` L1/L2.
- **PORT**: Carry over pure Rust domain logic/math/tests and adapt dependencies to L1/L2/L3.
- **REWRITE**: Re-implement cleanly for `egui/eframe/glow` + sparse tiled L3 architecture.
- **DEFER**: Explicitly out of Phase 9 scope (deferred to Phase 10+).

### 2.1 `photon-image` (19 files, 19,482 LOC)

| Legacy File | LOC | Responsibility | Phase 9 Class | Target in `photon-framework` |
|---|---:|---|---|---|
| `build.rs`, `src/native_codecs.rs` | 523 | `libopenjp2`/`libheif` probes & FFI | **REUSE** | Already superseded by `comp-image::{lazy_ffi, extended}` |
| `src/archive.rs` | 609 | Lazy `.cbz`/`.zip`/`.pdf` page session | **REUSE** | Already superseded by `comp-image::container` |
| `src/codec.rs` | 1,296 | Image decode/thumb + `decode_psd_stack` + atomic `.bak` save | **REUSE / PORT** | Decode via `comp-image`; **PORT** `decode_psd_stack` & atomic save/backup into `editor-core` (or `comp-image` helper) |
| `src/tile.rs` | 507 | `DirtyRect`, `TileId`, `TiledSurface` (`256×256`), tile diff/patch | **PORT** | `editor-core::tile` (upgrade with signed offsets, `TileRevision`, CoW, checked math, cancellation) |
| `src/layer.rs` | 2,896 | `Layer`, `LayerStack`, 7 `BlendMode`s, straight-RGBA8 compositor, masks, clipping, thumbs | **PORT / REWRITE** | `editor-core::{layer, compositor}` (port W3C straight-RGBA8 blend/mask/clip semantics; rewrite pixel storage from flat `Arc<RgbaImage>` to sparse `TiledSurface`) |
| `src/document.rs` | 4,772 | `EditorDocument`, `EditOp`, CoW/tile history, save/export | **REWRITE** | `editor-core::{document, history}` (multi-doc manager, metadata+tile-delta undo/redo, RAM & step budgets, typed `fw-runtime` commands) |
| `src/ora.rs` | 545 | OpenRaster (`.ora`) multi-layer ZIP/XML reader/writer | **PORT** | `editor-core::io::ora` (round-trip raster layers, offsets, visibility, opacity, blend modes) |
| `src/pixels.rs` | 1,505 | Adjustments, filters, resize/rotate/affine, brush dabs | **DEFER / PORT** | Minimal resize/thumbnail helpers if needed; full adjustments/filters/brush **DEFER** |
| `src/selection.rs`, `src/drawing.rs`, `src/healing.rs`, `src/liquify.rs`, `src/text.rs`, `src/vector.rs`, `src/vector_boolean.rs`, `src/align.rs` | 7,780 | Selection tools, drawing/fill/gradient, healing, liquify, text, vector, align | **DEFER** | Post-Phase 9 phases |

### 2.2 `photon-canvas` (5 files, 8,282 LOC)

| Legacy File | LOC | Responsibility | Phase 9 Class | Target in `photon-framework` |
|---|---:|---|---|---|
| `Cargo.toml` | 11 | `iced`/`wgpu` shader deps | **REWRITE** | Replace with `egui`/`glow` + `comp-egui-viewport` |
| `src/lib.rs` | 5,147 | `fit_geometry`, screen↔doc transforms, snap, input routing, `iced` shader program | **PORT / REWRITE** | **PORT** pure coordinate/fit/snap math to `comp-egui-viewport` & `editor-gui`; **REWRITE** input routing & `egui::Painter` overlays; **DEFER** Brush/Liquify/Healing/Vector/Gradient/Magnetic-Snap |
| `src/gpu.rs` | 2,163 | `wgpu` 2-stage `WGSL_SHADER`, `OVERLAY_WGSL_SHADER`, 512 MiB LRU cache | **REWRITE** | Extend `comp-egui-viewport::TiledViewportPool` (`eframe/glow`) with per-tile invalidation + partial overview update; drop `OVERLAY_WGSL_SHADER` in favor of `egui::Painter` |
| `src/transform.rs` | 388 | Pure OBB / 10-handle Free Transform affine math | **DEFER** | Pure math ready for future Transform phase |
| `src/vector_overlay.rs` | 573 | Bezier/vector overlay hit-testing | **DEFER** | Post-Phase 9 |

### 2.3 `photon-protocol` (11 files, 4,877 LOC)

| Legacy File | LOC | Responsibility | Phase 9 Class | Target in `photon-framework` |
|---|---:|---|---|---|
| `src/lib.rs` | 107 | Extensions, `Workspace` enum | **REUSE** | Extensions/MIME already in `comp-open`; independent L3 app needs no `Workspace` |
| `src/command.rs` | 1,373 | ~105 `Command` variants, `Query`, `Event` | **PORT** | Subset Phase 9 commands (Document/Tab/Layer/Mask/History/IO/Canvas-Nav/Diagnostics) into `editor-protocol` |
| `src/state.rs` | 338 | `EditorState`, `EditorTabSummary`, `UiStateSnapshot` | **PORT** | `editor-protocol` (authoritative lightweight state snapshot, zero pixel buffers) |
| `src/editor_types.rs` | 987 | `BlendMode`, `LayerSummary`, geometry/adjustment/tool types | **PORT** | Port Phase 9 layer/blend/document types; **DEFER** brush/liquify/healing/gradient/vector/plugin types |
| `src/layout.rs` | 741 | Editor panels, AA mode, theme, backup config | **PORT** | Split into per-app `EditorConfig` (`config.json`) & `EditorUiState` (`ui_state.json`) |
| `src/vector_types.rs` | 766 | `LayerKind` + vector shapes/paths | **PORT / DEFER** | Keep `LayerKind` enum (`Raster`, `Vector`, `Text`, `Group`, `Adjustment`); **DEFER** vector payloads |
| `src/text_types.rs`, `src/ai.rs`, `src/batch.rs`, `src/translate.rs` | 527 | Text, AI, Batch, Viewer OCR/Translate | **DEFER** | Post-Phase 9 |

### 2.4 `photon-editor` (19 files, 10,824 LOC) & `photon-app-editor` (3 files, 1,198 LOC)

| Legacy File | LOC | Responsibility | Phase 9 Class | Target in `photon-framework` |
|---|---:|---|---|---|
| `photon-editor/src/shortcuts.rs` | 792 | Conflict-tested shortcut table | **PORT** | `editor-gui::shortcuts` (adapt to `egui::Key` for Phase 9 actions) |
| `photon-editor/src/tools.rs` | 429 | 15 `EditorToolGroup`s, flyout structure | **PORT** | `editor-gui::tools` (Phase 9 active: Move/Hand/Zoom/Guides; rest explicitly disabled/marked unsupported) |
| `photon-editor/src/state.rs`, `tabs.rs`, `viewport_chrome.rs` | 1,377 | `DimensionInputState`, tab close helpers, zoom/scrollbar math | **PORT / REWRITE** | Port pure math/helpers; rewrite widgets in `egui` + `comp-egui-kit` |
| `photon-editor/src/workspace.rs`, `layers_history.rs`, `tool_options.rs`, `menus.rs`, `panel_splitter.rs`, `widgets.rs`, `messages.rs` | 4,580 | `iced` workspace, panels, menus, splitters, flat message enum | **REWRITE** | `editor-gui::components::*` built directly on `egui` + `comp-egui-kit` (`menubar_row`, `sidebar_container_side`, `floating_panel`, `labeled_scrubber`, `popup_menu_with_options`, `dual_list_organizer_with_priority`, `settings_dialog`) |
| `photon-editor/src/dialogs.rs` | 551 | Color picker + Export dialog | **REUSE / PORT** | Reuse `comp-egui-kit::color_picker_dialog`; port New Document / Save As / Export dialog UX |
| `photon-editor/src/{gradient_ui,text_ui,vector_ui,ai_ui,clipboard_paste}.rs` | 3,035 | Gradient, Text, Vector, AI, SmartPaste UI | **DEFER** | Post-Phase 9 |
| `photon-app-editor/src/{main,app,core}.rs` | 1,198 | `iced::daemon` boot, minimal single-doc core | **REWRITE** | 6-crate L3 app `crates/apps/image-editor/{protocol,core,host,headless,cli,gui}` mirroring `image-browser` |

---

## 3. `photon-framework` Integration Checklist (Zero-Violation Gates)

1. **`Cargo.toml`**:
   - Add 6 workspace members: `crates/apps/image-editor/{protocol,core,host,headless,cli,gui}`.
   - Add `gui` & `cli` to `default-members`; add `editor-protocol`, `editor-core`, `editor-host` to `[workspace.dependencies]`.
   - New crates needed for ORA XML (verify minimal deps): `roxmltree` + `xmlwriter` (or lightweight hand-written XML writer + `roxmltree` reader) in `editor-core` only; `zip` and `psd` are already in `[workspace.dependencies]`.
2. **`scripts/check_deps.py`**:
   - Remove premature-roadmap block (`"editor"` check at lines 184–189).
   - Gate #4: add `editor-protocol`, `editor-core`, `editor-host`, `editor-headless` to non-GUI app packages; add `editor-gui` to forbidden GUI set.
   - Gate #5: add `editor-cli` to CLI packages; add `editor-core`, `editor-host`, `editor-gui` to forbidden CLI set.
3. **`scripts/app.py` & `packaging/linux/`**:
   - `APP_SPECS["editor"]` is **already defined** (`photon-image-editor`, `photon-image-editorctl`, `photon-image-editor-headless`, `io.github.tienv2i.Photon.ImageEditor`, `PHOTON_EDITOR_*`).
   - Add Linux `.desktop.in` and `.svg` icons for `ImageEditor` and `ImageEditor.Dev` under `packaging/linux/`.
4. **L2 Shared Component Extensions (Minimal, Non-Regressing)**:
   - `comp-egui-kit/src/icons.rs`: Add Editor vector icons (`Undo`, `Redo`, `Save`, `Layers`, `History`, `Move`, `Hand`, `Eye`, `EyeOff`, `Lock`, `Unlock`, `Mask`, `ClipMask`, `Plus`, `Trash`, `Duplicate`, `Grid`, `Ruler`).
   - `comp-egui-viewport`: Add opt-in per-tile invalidation, partial overview `set_partial`, optional `TextureFilter::Nearest`, and inverse `screen_to_image` helper without altering `image-viewer`'s existing `paint_tiled_image` contract.

---

## 4. Pre-Phase 9 Baseline Metrics (Captured Before Any L2/L3 Edits)

### 4.1 `just check`
- **Status**: **PASS** (all 25 crates: 8 L1, 5 L2, 12 L3)
  - `python3 scripts/check_deps.py`: `ALL DEPENDENCY GATES PASSED`
  - `cargo fmt --all -- --check`: PASS
  - `cargo clippy --workspace --all-targets -- -D warnings`: PASS
  - `cargo test --workspace` + `cargo test -p fw-ipc --features server`: PASS (0 failures)

### 4.2 `python3 scripts/verify_e2e_and_bench.py` (Viewer Dev Baseline, 10 Warm Runs)

| Metric | Headless (median / p95) | GUI Glow (median / p95) |
|---|---:|---:|
| `core_ready_ms` | `8.59 ms` / `10.72 ms` | `9.16 ms` / `11.44 ms` |
| `control_ready_ms` | `9.59 ms` / `11.68 ms` | `10.03 ms` / `12.59 ms` |
| `content_ready_ms` | `12.97 ms` / `14.55 ms` | `13.96 ms` / `17.95 ms` |
| `gui_frame_ready_ms` | — | `243.15 ms` / `288.00 ms` |
| `screenshot_capture_ms` | — | `89.67 ms` / `106.55 ms` |
| `quit_to_exit_ms` | `16.99 ms` / `20.04 ms` | `97.91 ms` / `106.62 ms` |
| `peak_rss_mib` | `21.38 MiB` / `21.38 MiB` | `78.69 MiB` / `79.04 MiB` |
| Scenarios A/B/C/D | All PASS (`replay_divergences = 0`, `ui_tree_node_count = 30`, `mcp_responses_verified = 5`, `fault_checks = 9`) | |
