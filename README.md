# Photon Image Suite (`0.1.7-dev`)

**Bộ ứng dụng ảnh gốc hiệu năng cao viết bằng Rust (`egui`/`eframe Glow`), xây dựng trên kiến trúc Automation-First của [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework).**

Repository này chứa **3 ứng dụng độc lập (tầng L3)** cùng chia sẻ hạ tầng L1 (`fw-*`) và thư viện dùng chung L2 (`comp-*`) từ `photon-framework`:

- **Photon Viewer (`photon-image-viewer`)**: Trình xem ảnh khởi động tức thì (*Zero-Wait*), `VolumeIoGate` thích ứng `tmpfs`/`SSD`/`HDD`/`NTFS`, Filmstrip ảo hóa `O(visible)`, `512×512` `TiledViewportPool` + Tier-3 streaming (PNG/TIFF/JPEG/QOI/BMP/TGA/PNM/Farbfeld/SVG), đọc trực tiếp **`.cbz`/`.zip`/`.pdf`**, chế độ **Manga Dual Spread (RTL/LTR)** & **Manhwa Vertical Strip**, Color & Light phiên, Quick Actions **24 mục tách lẻ + Pin priority**.
- **Photon Manager (`photon-image-manager`)** *(refactor từ `image-browser`)*: Trình quản lý thư viện ảnh `O(visible)` với 3 chế độ **`[Grid | List | Details]`**, bộ nhớ đệm thumbnail QOI `.phth`, dock & floating multi-edge **`Quick Access`**, **`Explorer`** (`/`), **`Preview`**, **`Info & Inspector`**, thao tác tệp XDG Trash/Copy/Move/Rename, mở ảnh trực tiếp sang Viewer.
- **Photon Editor (`photon-image-editor`)**: Trình biên tập ảnh không phá hủy với **`256×256` sparse Copy-on-Write tiles** (`0 B` cho layer rỗng `16K×16K`), 7 chế độ hòa trộn W3C Straight-RGBA8, Mask & Clipping chains, `TilePixelDelta` + `gesture_id` Undo/Redo, `CompositorWorker` nền + GPU `512×512` `TiledViewportPool`, đọc/ghi **OpenRaster (`.ora`) round-trip**, nhập layer stack **`.psd`**, và Save/Export nguyên tử `.tmp`/`.bak` chống silent flatten.

## Kiến trúc & Cách Kết nối với `photon-framework`

```text
Photon Image Suite (0.1.7-dev — 18 L3 crates)
├── crates/apps/image-viewer/{protocol,core,host,headless,cli,gui}   -> photon-image-viewer[ctl|-headless]
├── crates/apps/image-manager/{protocol,core,host,headless,cli,gui}  -> photon-image-manager[ctl|-headless]
└── crates/apps/image-editor/{protocol,core,host,headless,cli,gui}   -> photon-image-editor[ctl|-headless]
        │
        ▼ Cargo Git dependency (`https://github.com/tienv2i/photon-framework.git`)
photon-framework (L1 fw-* 8 crates + L2 comp-* 5 crates)
```

- **Local Co-Development**: Để thử nghiệm đồng thời thay đổi trong `../photon-framework`, bỏ comment block `[patch."https://github.com/tienv2i/photon-framework.git"]` trong [`.cargo/config.toml`](.cargo/config.toml).
- **Nhánh Legacy**: Mã nguồn kiến trúc cũ (`iced`/`wgpu`) trước khi tách framework được bảo toàn tại nhánh `legacy` (`wip-legacy` cho trạng thái local trước tách).

## Lệnh Build, Chạy, Test, Tạo App & Cài đặt

```bash
# 1. Xem danh sách ứng dụng, packages, binaries và đường dẫn config riêng
just apps

# 2. Tạo app L3 6-crate mới (protocol/core/host/headless/cli/gui)
just new-app <name>

# 3. Build / Test / Run / Dev theo app (mặc định dev nhanh; thêm build-release khi phát hành)
just build viewer --with-headless
just test editor
just run viewer -- /path/to/photo.png
just dev manager

# 4. Cài đặt Prod hoặc kênh Dev song song (-dev + .Dev.desktop) vào ~/.local
just install-user viewer
just install-dev viewer        # tạo photon-image-viewer-dev
just install-dev manager       # tạo photon-image-manager-dev
just install-dev editor        # tạo photon-image-editor-dev
just relink-dev viewer

# 5. Cổng kiểm tra kiến trúc, clippy, tests & E2E OpenGL verification
just check
python3 scripts/verify_e2e_and_bench.py
python3 scripts/verify_phase6_ux_reader_modes.py
python3 scripts/verify_phase7_manager.py
python3 scripts/verify_phase8_containers_and_streaming.py
python3 scripts/verify_phase9_editor.py
```

## Tài liệu Dự án

- [AGENTS.md](AGENTS.md) — Entry point cho mọi coding agent, ranh giới 6-crate L3 và 8 Luật Thiết kế UI.
- [docs/HANDOFF.md](docs/HANDOFF.md) — Trạng thái bàn giao liên phiên, quyết định kiến trúc, backlog ưu tiên & hướng dẫn tiếp tục.
- [opencode.json](opencode.json) — Cấu hình OpenCode tối giản cấp dự án (tái sử dụng `AGENTS.md`, `docs/HANDOFF.md` và `.agents/skills/`).
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — Kiến trúc L3 Image Suite, Adaptive I/O, Filmstrip/Compositor pipeline & Build/Install-Dev.
- [docs/CLI.md](docs/CLI.md) — Đặc tả CLI (`*ctl`), Per-App Config & MCP (`2024-11-05`) contract.
- [docs/STATE.md](docs/STATE.md) — Trạng thái hiện tại (`Implemented / Verified / Deferred`).
- [docs/TEST-REPORT.md](docs/TEST-REPORT.md) — Báo cáo kiểm thử hồi quy, `strace`, screenshots OpenGL & benchmarks.
- [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md) — Nhật ký triển khai qua từng giai đoạn.

## Giấy phép

Phát hành theo [Apache License 2.0](LICENSE) — Copyright (c) 2026 `tienv2i`. Xem thêm [NOTICE](NOTICE).
