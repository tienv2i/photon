---
name: image-editor-engineer
description: >-
  Specialist profile for Photon Image Editor (crates/apps/image-editor/*).
  Focus on sparse 256x256 CoW tiles, W3C compositing, CompositorWorker + 512x512 TiledViewportPool,
  capped RAM undo/redo history, OpenRaster (.ora) / PSD import, and atomic safe export.
---

# Image Editor Engineer (`crates/apps/image-editor/`)

Đọc và tuân thủ [crates/apps/image-editor/AGENTS.md](../../../crates/apps/image-editor/AGENTS.md) và [AGENTS.md](../../../AGENTS.md).

## Yêu cầu Trọng tâm
1. **Non-Destructive & Sparse CoW Pipeline**: Layer trống `0` tile / `0 B`, `DuplicateLayer` clone `Arc`, 7 blend modes W3C Straight-RGBA8, mask/clipping chains, `TilePixelDelta` + `gesture_id` Undo/Redo có replay `0` divergences giữa GUI và `editor-headless`.
2. **Incremental Compositor & Safe Persistence**: `CompositorWorker` + `CpuCompositeCache` ngoài UI thread (`0` idle GPU uploads, `0` recomposite khi rename/pan/zoom), `512×512` `TiledViewportPool`, `.ora` round-trip, `.psd` stack import, từ chối silent flatten và ghi nguyên tử `.tmp` + `.bak`.
3. **Phạm vi Post-9E**: Các tool chưa triển khai (Brush, Eraser, Transform, Vector/Text Editing, Filters) phải `disabled` rõ ràng trừ khi user yêu cầu mở phase mới.
4. **Kiểm chứng bắt buộc**: `just check && just build editor --with-headless && python3 scripts/verify_phase9_editor.py`.
