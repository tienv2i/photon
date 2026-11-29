# Kiến trúc Photon Image Suite (`0.1.7-dev`)

> **Ghi chú giai đoạn**: Bộ **3 ứng dụng L3** (`photon-image-viewer`, `photon-image-manager`, `photon-image-editor`) trong repository `tienv2i/photon` phụ thuộc trực tiếp vào tầng hạ tầng **L1 (`fw-*`)** và thư viện dùng chung **L2 (`comp-*`)** từ [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework) qua Cargo Git dependency. Phiên bản `0.1.7-dev` hoàn tất chuẩn hóa `DialogFooterSpec` + staged draft cho cả 3 app, refactor toàn diện `image-browser` -> `image-manager`, và tách kho mã nguồn L1+L2 / L3 độc lập.

## 1. Mô hình Ba Tầng & Ranh giới Crate

### L1 & L2 — Nền tảng từ `tienv2i/photon-framework`
- **L1 (`fw-*`, 8 crates)**: `fw-protocol`, `fw-storage`, `fw-runtime`, `fw-observe` (kèm `ResizeWindow`, `WindowControl`), `fw-ipc` (gồm child readiness/shutdown), `fw-cli` (kèm MCP window tools), `fw-shell` (kèm `fw_shell::child`), `fw-automation` *(đặc tả chi tiết tại repository [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework))*.
- **L2 (`comp-*`, 5 crates)**: `comp-image` (24+ codecs, `.cbz`/`.zip`/`.pdf`, `.ora`/`.psd`, lazy `libheif.so.1`/`libturbojpeg.so.0`, `DecodeBudget` 3-tier, QOI `.phth` disk cache), `comp-dir-scan` (`name-first` `0` eager `stat()`, `SSD/HDD/FUSE/Network` probe, `browser`, `fs_ops`), `comp-open` (`48` MIME, `.cbz`/`.zip`/`.pdf`/`.ora`, `VirtualEntryRef`, magic sniffer, `file://` URI), `comp-egui-viewport` (`AutoFit`, `TiledViewportPool`, `ThumbnailTexturePool`, FPS-invariant `compute_scroll_zoom_factor`, `reader`, `window_control::WindowCommandController`), và `comp-egui-kit` (DPI, built-in `NotoSans-Regular.ttf`, Studio theme, icons, `dialogs::{system, custom, color_picker}` với `DialogFooterSpec`, `sidebar` dock/floating/tabbed/spring).

### L3 — Applications, Per-App Config & App-Local Components (`crates/apps/*`)
- **`viewer-protocol`**: Định nghĩa `ViewerCommand`, `ViewerQuery` (gồm `ViewportDiagnostics`), `ViewerEvent`, `ViewerState`, cùng cấu hình độc lập **`ViewerConfig` (`config.json` với `DecodeConfig::ram_budget_mib`, `CacheConfig::gpu_single_tex_max_edge` & `gpu_tile_budget_mib`, `WindowConfig`)**, **`ViewerUiState` (`ui_state.json`)**, `IoDiagnostics`, `FilmstripDiagnostics` và **`ViewportDiagnostics`**.
- **`viewer-core` *(0% GUI)***:
  - **Zero-Wait Single-File Open**: Mở 1 tệp đơn giải mã ngay ở Foreground với `ItemId` ổn định; quét thư mục cha chạy nền theo `collection_epoch` rồi hợp nhất danh sách quanh `ItemId` đang xem mà không giải mã lại hay làm giật zoom/pan. Mở danh sách nhiều tệp tường minh (`OpenFiles`) giữ nguyên danh sách truyền vào, không tự quét thư mục cha.
  - **`VolumeIoGate` (`io_admission.rs`)**: Quản lý ngân sách I/O theo từng thiết bị lưu trữ (`volume_id`), dành riêng **1 slot ưu tiên cho Foreground (latest-wins)**, cache thông tin ổ đĩa theo thư mục cha và tự động chuyển giữa `Fast` (`SSD`/`tmpfs`: cho phép prefetch 1 ảnh kế tiếp và 2 worker thumbnail) với `Conservative` (`HDD ROTA=1` / `NTFS` / `FUSE` / `Network` / `Unknown`: giới hạn nền `1`, tắt prefetch, tự động hoãn quét/thumbnail khi Foreground đang đọc).
- **`viewer-gui` *(App-local UI & Thumbnail Pipeline)***:
  - `src/components/{top_bar,canvas_stage,filmstrip,inspector_panel,appearance_popover,status_bar}.rs`
  - `src/thumbnail_coordinator.rs`: Khởi tạo lười (0 tác vụ khi Filmstrip OFF), khử trùng lặp, ưu tiên ô gần tâm vùng nhìn, hàng đợi tối đa `64`, RAM LRU `32 MiB`, Negative Error Cache `15s` TTL và huỷ hợp tác tức thì qua `visibility_epoch` / `collection_epoch`.
  - `src/thumbnail_textures.rs`: GPU `TextureHandle` LRU `32 MiB` độc lập với ảnh chính, giới hạn tối đa `3` texture uploads/frame và giải phóng tức thì toàn bộ VRAM thumbnail khi ẩn Filmstrip.

- **`editor-protocol` / `editor-core` / `editor-host` / `editor-headless` / `editor-cli` / `editor-gui` (`crates/apps/image-editor/*`)**:
  - **Core Document & Sparse CoW Tiles (`editor-core`)**: Quản lý đa tài liệu (`SharedDocumentStore` dùng `Arc<RwLock<...>>` — `0` pixel payload qua IPC/watch/journal). Mỗi Raster layer lưu `TiledSurface` (`256×256` RGBA8 tiles) và `TiledMask` (`256×256` alpha tiles) dạng thưa: layer trống trên canvas `16384×16384` cấp phát **`0` tiles / `0 B`**; `DuplicateLayer` nhân bản con trỏ `Arc` (`0` byte pixel sao chép, tách tile đơn lẻ khi ghi). Hỗ trợ 7 chế độ hòa trộn W3C Straight-RGBA8 (`Normal`, `Multiply`, `Screen`, `Overlay`, `Darken`, `Lighten`, `Difference`), liên kết/ngắt liên kết mask, clipping chains và lịch sử `HistoryOp` + gộp thao tác kéo liên tục (`gesture_id`).
  - **Incremental Compositor & GPU Stage (`editor-core::compositor`, `editor-gui::{compositor_worker,canvas_stage}`)**: `CompositorWorker` sở hữu `CpuCompositeCache` ngoài luồng UI, chỉ tái tổng hợp các tile bẩn, hủy ngay tác vụ cũ (`cancelled_jobs`) khi đổi document/revision/generation, và chỉ đánh thức repaint khi có kết quả hoàn tất (`0` idle GPU uploads). `TiledViewportPool` trình chiếu qua `512×512` (`510 + 1 px` guard border chống nứt đường ghép tại zoom lẻ, `Linear` `< 4.0×` và `Nearest` `>= 4.0×`), không bao giờ cộng dồn alpha giữa overview và tile chi tiết.
  - **Persistence & Safe Export (`editor-core::io`, `comp-image::extended`)**: Đọc/ghi OpenRaster `.ora` (`mimetype` Stored đầu tiên, `stack.xml` + lồng `<stack>`, `data/layer_*.png` crop thưa + `1×1` cho layer trống, `mergedimage.png` stream theo dải, `Thumbnails/thumbnail.png <= 256×256`, kèm metadata `photon:*` bảo toàn mask/clipping), nhập layer stack `.psd` (`decode_psd_stack` bọc `catch_unwind`), từ chối silent flatten khi lưu định dạng phẳng (`flatten_confirmation_required`), chặn ghi đè tệp nguồn (`cannot_overwrite_source`), và ghi nguyên tử `.tmp` + sao lưu `.bak` qua `fw-storage`.

---

## 2. Cơ chế Command Wrapper (`justfile` + `scripts/app.py`), Build, Install, `install-dev` Song Song & Config Riêng Từng App

1. **Command Wrapper & Scaffold (`justfile` + `scripts/app.py` + `scripts/check_deps.py`)**:
   - `just new-app <name>`: tự động tạo ứng dụng L3 6-crate mới (`crates/apps/<name>/{protocol,core,host,headless,cli,gui}`), đăng ký vào `Cargo.toml` và được `scripts/app.py` / `scripts/check_deps.py` tự động nhận diện.
   - `just build`, `just test`, `just run`, `just dev`, `just check`: thao tác chọn lọc theo từng app (`viewer`, `manager`, `editor`, app mới hoặc `all`), giữ nguyên nguyên tắc không kéo code ứng dụng khác hay kéo GUI vào bản `headless`/`cli`.
2. **Cài đặt Prod vs `install-dev` Song Song Không Xung Đột**:
   - **Kênh Prod (`just install viewer` / `just install-user viewer`)**: Biên dịch `--release`, cài `photon-image-viewer`, `photon-image-viewerctl` và `io.github.tienv2i.Photon.ImageViewer.desktop` chạy với `--profile prod` (`~/.config/photon-image-viewer/config.json`).
   - **Kênh Dev (`just install-dev viewer`)**: Mặc định cài vào `~/.local` (không cần `sudo`), tạo bộ wrapper hậu tố `-dev` (`photon-image-viewer-dev`, `photon-image-viewerctl-dev`) tự gán `PHOTON_VIEWER_PROFILE=dev` liên kết trực tiếp tới `target/debug` (hoặc `--copy` sang `libexec/`), đi kèm `io.github.tienv2i.Photon.ImageViewer.Dev.desktop` (`StartupWMClass=io.github.tienv2i.Photon.ImageViewer.Dev` + icon gắn nhãn `DEV`). Bản Prod và bản Dev chạy đồng thời với icon taskbar, socket IPC, log và `config.json` tách rời 100%.

---

## 3. Cơ chế Chuẩn hóa DPI & Chống Double Scaling (GNOME / KDE / Windows)

`comp-egui-kit::dpi` duy trì 4 bất biến:
1. Không bao giờ nhân `native_pixels_per_point`, `GDK_SCALE` hay `Xft.dpi / 96` vào `ctx.set_zoom_factor(...)` (`effective_zoom_factor == user_ui_scale`).
2. Trên X11 và Windows, cố định `os_text_scale = 1.0`.
3. Trên GNOME Wayland thuần, chỉ áp dụng `text-scaling-factor` vào `os_text_scale` khi chưa bị gộp vào `native_pixels_per_point`.
4. Không nhân tích lũy `Style.text_styles` qua từng frame.

## 4. Tự động hóa CI & Tính sẵn sàng Đa nền tảng

- [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) chạy 2 job:
  - `linux-check` (`ubuntu-24.04`): `scripts/check_deps.py`, `cargo fmt --check`, `clippy --locked -D warnings`, `cargo test --locked --workspace`, `scripts/app.py build all --role headless` và offline CLI smoke checks.
  - `windows-core-cli-check` (`windows-latest`): `cargo check/test --locked` cho 9 crates `{viewer,manager,editor}-{protocol,core,cli}`. Các crate `*-{host,gui,headless}` đang chờ bổ sung `fw_ipc::server` cho `not(unix)` tại `photon-framework`.
