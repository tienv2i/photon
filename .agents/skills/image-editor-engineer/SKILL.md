---
name: image-editor-engineer
description: >-
  Specialist profile for the upcoming Photon Image Editor application (crates/apps/image-editor/*).
  Focus on non-destructive edit stack, GPU shader/tiled large-canvas editing, capped RAM undo/redo
  history, color fidelity, crisp shared UI controls via comp-egui-kit, and atomic safe export.
---

# Image Editor Engineer (`crates/apps/image-editor/` — Roadmap Profile)

> **Lưu ý**: Chỉ scaffold crate `crates/apps/image-editor/` khi người dùng yêu cầu bắt đầu phase triển khai Image Editor.

## Yêu cầu Trọng tâm khi Triển khai
1. **Non-Destructive Pipeline**: Giữ lịch sử lệnh chỉnh sửa deterministic qua `AppCore` (`fw-runtime` + `Journal`) để `undo`/`redo` và `journal replay` cho kết quả pixel đồng nhất 100% giữa GUI và Headless batch export.
2. **Quản lý RAM/VRAM & Độ chính xác Màu**: Đóng khung RAM cache cho undo snapshots, hỗ trợ canvas lớn không treo UI thread, tôn trọng màu trung tính (`comp-egui-kit` Studio Palette) và xuất file nguyên tử (`write_bytes_atomically` / backup an toàn).
3. **Dùng chung & Độc lập App**: Dùng chung `comp-image`, `comp-open`, `comp-egui-viewport`, `comp-egui-kit`; sở hữu riêng `config.json` (`~/.config/photon-image-editor[-dev]/config.json`), MIME trong `scripts/app.py`, bộ `editorctl` + `editor-headless` độc lập.
