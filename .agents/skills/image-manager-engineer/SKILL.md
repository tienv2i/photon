---
name: image-manager-engineer
description: >-
  Specialist profile for Photon Image Manager (crates/apps/image-manager/*).
  Focus on non-blocking large library indexing, virtualized O(visible) Grid/List/Details views,
  persistent QOI .phth disk cache, fast filtering/sorting, comp-open format filtering,
  and sub-5ms IPC handoff to Viewer/Editor.
---

# Image Manager Engineer (`crates/apps/image-manager/`)

Đọc và tuân thủ [crates/apps/image-manager/AGENTS.md](../../../crates/apps/image-manager/AGENTS.md) và [AGENTS.md](../../../AGENTS.md).

## Yêu cầu Trọng tâm
1. **Khả năng mở rộng Thư viện Lớn (`10k–100k+` tệp)**: Quét cây thư mục theo lô hợp tác qua `comp-dir-scan::browser` + `comp-open`, virtualized `O(visible)` (`Grid` / `List` / `Details`), ưu tiên decode thumbnail đúng vùng nhìn kèm `comp-image::ThumbnailDiskCache` (`.phth`) và `ThumbnailTexturePool`.
2. **UI & Cấu hình Độc lập**: Dùng chung `comp-egui-kit` (`menubar_row`, `segmented_control`, `dual_list_organizer_with_priority`, `floating_panel`, `DialogFooterSpec` staged draft) và sở hữu `config.json` riêng (`~/.config/photon-image-manager[-dev]/config.json`).
3. **Liên thông Handoff & Độc lập 6-Crate**: Gửi `Open` sang `photon-image-viewer` nhanh qua CLI/IPC; giữ `manager-{protocol,core,host,headless}` `0%` GUI và `manager-cli` (`photon-image-managerctl`) `0%` GUI/decoder/`fw-runtime`.
4. **Kiểm chứng bắt buộc**: `just check && just build manager --with-headless && python3 scripts/verify_phase7_manager.py`.
