---
name: image-manager-engineer
description: >-
  Specialist profile for the upcoming Photon Image Manager application (crates/apps/image-manager/*).
  Focus on non-blocking large library indexing, virtualized O(visible) thumbnail grid, persistent disk
  cache, fast filtering/sorting, comp-open format filtering, and sub-5ms IPC handoff to Viewer/Editor.
---

# Image Manager Engineer (`crates/apps/image-manager/` — Roadmap Profile)

> **Lưu ý**: Chỉ scaffold crate `crates/apps/image-manager/` khi người dùng yêu cầu bắt đầu phase triển khai Image Manager.

## Yêu cầu Trọng tâm khi Triển khai
1. **Khả năng mở rộng Thư viện Lớn (`10k–100k+` tệp)**: Quét cây thư mục theo lô hợp tác qua `comp-dir-scan` + `comp-open`, virtualized `O(visible)` grid (`egui`), ưu tiên decode thumbnail đúng vùng nhìn kèm disk cache có giới hạn dung lượng.
2. **UI & Cấu hình Độc lập**: Dùng chung `comp-egui-kit` (nút, toolbar, panel, dialog) và sở hữu `config.json` riêng (`~/.config/photon-image-manager[-dev]/config.json`) cùng slot khai báo sẵn trong `scripts/app.py`.
3. **Liên thông Handoff**: Gửi `Open` / `OpenFiles` sang `photon-image-viewer` hoặc `photon-image-editor` nhanh qua socket/URI mà không nhân bản process không cần thiết.
4. **Hạ tầng chuẩn**: Kế thừa trọn vẹn `fw-*` (Headless service, `managerctl` CLI + MCP `stdio`, replay journal & screenshot automation).
