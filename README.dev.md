# Photon Image Suite — Developer Guide

Tài liệu kỹ thuật dành riêng cho lập trình viên và AI coding agent làm việc trên monorepo `photon`.
Tài liệu hướng dẫn cho người dùng cuối: xem [README.md](README.md).

| Hạng mục | Chi tiết |
|---|---|
| Phiên bản | `1.0.0-beta.1` |
| Ngôn ngữ & Toolchain | Rust `edition = "2024"`, Toolchain `1.100.0` (`rust-toolchain.toml`) |
| UI Stack | `egui 0.37` + `eframe 0.37` (Glow / OpenGL 3.3+) |
| Workspace | 32 crate: 9 L1 (`fw-*`) + 5 L2 (`comp-*`) + 18 L3 (3 app × 6 crate) |
| Đóng gói Linux | `.deb`, `.rpm`, Arch `.pkg.tar.zst`, `.AppImage`, `.flatpak`, `.tar.gz` |
| Quy tắc AI Agent | [AGENTS.md](AGENTS.md) · [docs/HANDOFF.md](docs/HANDOFF.md) |

---

## 1. Kiến trúc 3 tầng (Single Repo, Strict Boundaries)

```text
crates/
├── framework/                 L1 — domain-agnostic, 0% GUI, 0% image decoder
│   ├── fw-protocol            DTO, Envelope, versioning, CapabilitySet
│   ├── fw-storage             AppBranding, Profile, AppPaths (XDG), atomic write
│   ├── fw-runtime             AppCore actor, dispatch/query, journal, replay
│   ├── fw-observe             logging, milestones, DebugRequest/Response, WindowControl
│   ├── fw-ipc                 Unix socket / named pipe NDJSON IPC (≤ 1 MiB)
│   ├── fw-cli                 CLI & JSON-RPC stdio helpers
│   ├── fw-mcp                 Unified Code Mode MCP gateway (`photon-mcp`, Rhai sandbox)
│   ├── fw-shell               LaunchLock, InstanceRecord, AppPluginBridge
│   └── fw-automation          IPC Scenario runner
│
├── components/                L2 — shared across all 3 L3 apps (no L3 deps)
│   ├── comp-image             decode 21+ formats, CBZ/ZIP/PDF, .ora, .psd, LUT, encode
│   ├── comp-dir-scan          name-first dir scan (0 eager stat), VolumeIoGate
│   ├── comp-open              format/MIME registry, VirtualEntryRef, magic sniffer
│   ├── comp-egui-viewport     fit transform, TiledViewportPool, ThumbnailTexturePool
│   └── comp-egui-kit          theme/DPI/font/icons, widgets, sidebar, dialogs, size_presets
│
└── apps/                      L3 — 6-crate isolation per application
    ├── image-viewer/{protocol,core,host,headless,cli,gui}
    ├── image-manager/{protocol,core,host,headless,cli,gui}
    └── image-editor/{protocol,core,host,headless,cli,gui}
```

### Quy tắc phụ thuộc bắt buộc (`scripts/check_deps.py`)

Hướng phụ thuộc một chiều **`L3 → L2 → L1`**:
- `*-protocol`: thuần DTO/serde, không `tokio`/`fw-runtime`/GUI/decoder.
- `*-core`, `*-host`, `*-headless`: **0% GUI** (`egui`, `eframe`, `rfd`, `comp-egui-*`, `*-gui`).
- `*-cli` (`*ctl`): **0% GUI**, **0% decoder**, **0% `fw-runtime`/`*-core`/`*-host`/`*-gui`**.
- `fw-mcp`: **0% L2/L3/GUI/decoder**.

---

## 2. Môi trường phát triển (Linux)

### Phụ thuộc hệ thống (Ubuntu / Debian)
```bash
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config clang lld \
  libgtk-3-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev \
  libheif-dev libturbojpeg0-dev poppler-utils imagemagick nasm
```

### Công cụ bổ sung (tuỳ chọn)
- [`just`](https://github.com/casey/just) (khuyến nghị; có thể gọi trực tiếp `python3 scripts/app.py ...`)
- `nfpm`, `rpm`, `zstd` (đóng gói `.deb`/`.rpm`/`.pkg.tar.zst`)
- `appimagetool` (đóng gói `.AppImage`)
- `flatpak`, `flatpak-builder` + `org.freedesktop.Platform//24.08` (đóng gói `.flatpak`)

---

## 3. Lệnh Build, Chạy & Cài đặt Dev

Tất cả recipe trong [justfile](justfile) đều gọi qua `scripts/app.py`:

```bash
# Liệt kê các app và đường dẫn config
just apps

# Build debug / release từng app (viewer | manager | editor | all)
just build editor
just build-release all
just build-headless viewer          # chỉ build core/host/headless/cli (0% GUI)
just build-mcp                      # build photon-mcp

# Chạy nhanh ở profile dev cô lập (không chạm config Prod)
just dev editor

# Cài đặt song song kênh Dev (-dev + .Dev.desktop) vào ~/.local
just install-dev viewer
just install-dev manager
just install-dev editor
just relink-dev editor              # cập nhật wrapper/.desktop không cần rebuild (~25 ms)

# Cài đặt kênh Prod vào ~/.local hoặc /usr/local
just install-user all
```

---

## 4. Kiểm chứng & Quality Gates

```bash
# Bộ 4 cổng kiểm chứng đầy đủ (giống CI)
just check
# Tương đương:
#   1. python3 scripts/check_deps.py
#   2. cargo fmt --all -- --check
#   3. cargo clippy --workspace --all-targets -- -D warnings
#   4. cargo test --workspace

# Chạy kiểm thử hẹp cho một crate
cargo test -p editor-core
cargo clippy -p editor-gui --all-targets -- -D warnings
```

### Script kiểm chứng E2E & OpenGL Screenshot
| Script | Phạm vi |
|---|---|
| `python3 scripts/verify_e2e_and_bench.py` | Viewer E2E + startup/RSS benchmark |
| `python3 scripts/verify_phase6_ux_reader_modes.py` | Viewer UX, reader modes, screenshots |
| `python3 scripts/verify_phase7_manager.py` | Manager indexing, virtualized views, cache |
| `python3 scripts/verify_phase8_containers_and_streaming.py` | CBZ/ZIP/PDF containers & huge image streaming |
| `python3 scripts/verify_phase9_editor.py` | Editor sparse 16K tiles, compositor, `.ora`/`.psd` |
| `python3 scripts/verify_editor_object_select.py` | Editor Select, Path Select, Align/Distribute |

---

## 5. Đóng gói Linux & Phát hành (Release Pipeline)

### Đóng gói cục bộ (`scripts/package_linux.py`)

```bash
# 1. Build 7 binary release
cargo build --locked --release \
  -p viewer-gui -p viewer-cli \
  -p manager-gui -p manager-cli \
  -p editor-gui -p editor-cli \
  -p fw-mcp

# 2. Đóng gói các định dạng mong muốn (đầu ra nằm tại dist/)
just package-linux deb,rpm,arch,tarball
just package-linux appimage
just package-linux flatpak
just package-linux all
```

Cấu hình đóng gói nằm tại [packaging/linux/](packaging/linux/):
- `nfpm.yaml`: định nghĩa gói `.deb`, `.rpm`, và Arch `.pkg.tar.zst`.
- `appimage/AppRun`: launcher thông minh hỗ trợ `AppImage [viewer|manager|editor|mcp|*ctl]`.
- `flatpak/io.github.tienv2i.Photon.yml`: manifest Flatpak (`org.freedesktop.Platform//24.08`).
- `io.github.tienv2i.Photon.metainfo.xml`: AppStream metadata.
- `io.github.tienv2i.Photon.Image{Viewer,Manager,Editor}.{desktop.in,svg}`: desktop entries & icons.

### GitHub Actions CI & Release Workflows
- [`.github/workflows/ci.yml`](.github/workflows/ci.yml): chạy trên mọi push/PR vào `main` (`linux-check` + `windows-core-cli-check`).
- [`.github/workflows/release.yml`](.github/workflows/release.yml): kích hoạt tự động khi push tag `v*` (hoặc chạy tay qua `workflow_dispatch`):
  1. `build-linux-release`: build + strip 7 binary release một lần duy nhất.
  2. `package-deb-rpm-arch`: đóng gói & kiểm tra metadata `.deb`, `.rpm`, `.pkg.tar.zst`, `.tar.gz`.
  3. `package-appimage`: đóng gói `.AppImage` không cần FUSE (`--appimage-extract-and-run`).
  4. `package-flatpak`: đóng gói bundle `.flatpak` đơn tệp.
  5. `publish-release`: sinh `SHA256SUMS.txt` và tạo GitHub Release (tự động gắn cờ `prerelease` cho tag chứa `-beta`/`-alpha`).

### Quy trình tạo bản phát hành mới
1. Cập nhật `[workspace.package] version` trong `Cargo.toml` và đồng bộ `Cargo.lock` (`cargo check --workspace`).
2. Cập nhật phiên bản trong `packaging/linux/io.github.tienv2i.Photon.metainfo.xml`, `README.dev.md`, `docs/HANDOFF.md`.
3. Chạy `just check`.
4. Commit, gắn tag `git tag -a v<version> -m "Photon Image Suite <version>"` và push `main` cùng tag lên `origin`.

---

## 6. Automation: CLI (`*ctl`), Headless & MCP

Mọi thao tác GUI đều đi qua cùng một `AppCore` actor và có thể điều khiển tự động qua IPC:

```bash
# Điều khiển instance đang chạy hoặc kiểm tra UI tree
photon-image-editorctl state
photon-image-editorctl ui-tree
photon-image-viewerctl open /path/to/image.png

# Khởi chạy MCP gateway hợp nhất (stdio JSON-RPC)
photon-mcp
```

Chi tiết lệnh & schema: [docs/CLI.md](docs/CLI.md).

---

## 7. Bản đồ tài liệu

| Tài liệu | Nội dung |
|---|---|
| [AGENTS.md](AGENTS.md) | Luật phát triển & 16 quy tắc thiết kế giao diện `comp-egui-kit` |
| [crates/apps/image-viewer/AGENTS.md](crates/apps/image-viewer/AGENTS.md) | Quy tắc riêng cho Photon Viewer |
| [crates/apps/image-manager/AGENTS.md](crates/apps/image-manager/AGENTS.md) | Quy tắc riêng cho Photon Manager |
| [crates/apps/image-editor/AGENTS.md](crates/apps/image-editor/AGENTS.md) | Quy tắc riêng cho Photon Editor (Seamless IDE Dock, `ALL_FILTER_CATALOG`) |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Kiến trúc sâu L1/L2/L3, I/O gate, tiled rendering |
| [docs/COMPONENTS.md](docs/COMPONENTS.md) | API các shared component L2 |
| [docs/CLI.md](docs/CLI.md) | Danh mục lệnh CLI `*ctl` & MCP |
| [docs/CONFIG.md](docs/CONFIG.md) | Schema cấu hình, đường dẫn XDG, biến môi trường |
| [docs/HANDOFF.md](docs/HANDOFF.md) | Trạng thái hiện tại giữa các phiên phát triển |
