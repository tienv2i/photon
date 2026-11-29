# Kiến trúc Photon Image Suite (`0.1.7-dev`)

> **Ghi chú giai đoạn**: Bộ **3 ứng dụng L3** (`photon-image-viewer`, `photon-image-manager`, `photon-image-editor`) trong repository `tienv2i/photon` phụ thuộc trực tiếp vào tầng hạ tầng **L1 (`fw-*`)** và thư viện dùng chung **L2 (`comp-*`)** từ [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework) qua Cargo Git dependency. Phiên bản `0.1.7-dev` hoàn tất chuẩn hóa `DialogFooterSpec` + staged draft cho cả 3 app, refactor toàn diện `image-browser` -> `image-manager`, và tách kho mã nguồn L1+L2 / L3 độc lập.

## 1. Mô hình Ba Tầng & Ranh giới Crate

### L1 — Deep Framework (`crates/framework/*`)
Hạ tầng sâu hoàn toàn độc lập với GUI, image codec và domain ứng dụng (`8` crates):
- `fw-protocol`: Hợp đồng `Envelope<C>`, `ProtocolCommand`, `CommandResponse`, `ProtocolError`, `ClientKind`, `UiText`.
- `fw-storage`: Định danh `AppBranding` / `AppIdentity`, đường dẫn cô lập theo `(app_id, profile, instance_id)` (`config.json` cấp app/instance tách khỏi `ui_state.json`), ghi JSON/bytes nguyên tử tự phục hồi lỗi, `RecentItemsFile` (`recent.json`), và nhật ký `Journal`.
- `fw-runtime`: Actor điều phối `AppCore` (`CoreRuntime`, `CoreHandle`, `RuntimeContext`), kiểm tra `expected_revision` và bộ đệm `idempotency_key`.
- `fw-observe`: Hợp đồng debug độc lập GUI (`CapabilitySet`, `ReadinessMilestones`, `DebugRequest`/`DebugResponse`, `ScreenshotArtifact`, `UiTreeReport`), `DebugRouter` có deadline, JSONL tracing subscriber.
- `fw-ipc`: Giao thức NDJSON qua Unix domain socket (`0o600` + kiểm tra UID `SO_PEERCRED`), tách riêng feature `client` và `server`.
- `fw-cli`: Tiện ích in JSON ổn định và cầu nối MCP (`2024-11-05`) qua `stdio`.
- `fw-shell`: Khóa khởi chạy độc quyền `flock` (`LaunchLock`) và đăng ký phiên chạy (`InstanceRegistrationGuard`).
- `fw-automation`: Phát lại nhật ký lệnh (`replay`) trong sandbox cô lập và trình chạy kịch bản tự động JSON/JSONL.

### L2 — Shared Components (`crates/components/*`)
> Xem tài liệu chi tiết từng API & quy ước tái sử dụng tại [`docs/COMPONENTS.md`](COMPONENTS.md). **Luôn ưu tiên sử dụng và mở rộng trực tiếp `comp-*` sẵn có thay vì tạo crate mới.**

Các thư viện chức năng chọn lọc để tái sử dụng giữa Viewer, Browser và Editor — **không bọc hay thay thế `egui`**, không phụ thuộc L1/L3 (`5` crates):
- `comp-image` *(Non-GUI)*: Giải mã thuần Rust đa định dạng (`PNG/APNG`, `JPEG`, `WebP`, `GIF`, `BMP`, `TIFF`, `QOI`, `TGA`, `ICO/CUR/ICNS`, `PNM`, `HDR`, `EXR`, `Farbfeld`, `DDS`, `AVIF`, `JXL`, `SVG/SVGZ`, `PSD`, Camera `RAW` preview), kết hợp **lazy `dlopen("libheif.so.1")`** (`OnceLock`, `0.00 ms` startup overhead) cho **`HEIC/HEIF/HIF`** (+ CLI fallback), **3 chế độ `DecodeBudget`** (`SingleTexture` / `TiledLod` với Base Overview + LOD MipPyramid + padded `512×512` tile có `1 px` viền clamp / `StreamedOverview` `png::Decoder::next_row` `O(width)`), xoay EXIF (`1..=8`) và sinh thumbnail **`128 / 192 / 256 / 384 px`**.
- `comp-dir-scan` *(Non-GUI, 0 image decoder)*: Quét thư mục `name-first` theo lô (`batch_size = 256`) có cờ huỷ hợp tác `AtomicBool`, lọc tên/đuôi tệp trước khi dùng `d_type` từ `getdents64` (**0 lời gọi `stat()` háo hức**), sắp xếp tự nhiên (`img2` < `img10`) bảo toàn nguyên vẹn `PathBuf` gốc, và dò phương tiện lưu trữ không cần quyền root (`statfs` + `/sys/dev/block/.../queue/rotational` + fallback `/proc/self/mountinfo` cho `btrfs`).
- `comp-open` *(Non-GUI, 0 image decoder)*: Nguồn sự thật chung cho `21` nhóm định dạng (`61` phần mở rộng, `44` MIME XDG — tạm hoãn `cbz/zip/pdf`), magic-byte sniffer (kể cả ISO-BMFF `ftyp` `heic`/`heif`/`avif`), giải mã `file://` URI có ký tự Unicode/dấu cách, mở rộng thư mục và bộ lọc hộp thoại OS.
- `comp-egui-viewport` *(Direct `egui` helper)*: Phép tính hình học `fit / zoom / pan`, **`compute_startup_window_fit` (`AutoFit`)**, **`compute_edge_nav_overlap`**, `GenerationTextureCache` (kèm `OVERVIEW_TEXTURE_OPTIONS` hardware mipmap), **`TiledViewportPool`** (tái sử dụng texture slot `glTexSubImage2D` qua `set_partial`, prefetch vành 1 tile, trần `<= 4` upload/frame), callback chụp `ViewportCommand::Screenshot` và `SemanticCollector`.
- `comp-egui-kit` *(Direct `egui` UI Kit cho GNOME, KDE Plasma, Windows)*: `dpi` (chống double scaling), `fonts` (mặc định nhúng duy nhất `NotoSans-Regular.ttf` `607.9 KiB`, `0` đọc OS font cache + `FontSourcePolicy`), `theme` (`Dark`/`Light`/`System` + `DesignTokens` / `PaletteTokens`), `icons` (vector painter gồm `ImageFile`, `Settings`...), **`dialogs::{system, custom}`** (nhánh `system`: `PendingDialog`/`rfd` + `paint_modal_lock_scrim`; nhánh `custom`: `modal_dialog`, `confirm_dialog`, `popover_window`, `settings_dialog`), `drop_target` (OS drag-and-drop) và `widgets` dùng chung (gồm `edge_nav_button`).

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

## 2. Cơ chế Build, Install, `install-dev` Song Song & Config Riêng Từng App

1. **Biên dịch chọn lọc (`justfile` + `scripts/app.py`)**:
   - Mỗi ứng dụng (`viewer`, tương lai `browser`, `editor`) khai báo danh sách package riêng trong `scripts/app.py`. Lệnh `just build viewer` hoặc `just build-headless viewer` chỉ biên dịch đúng các crate của `viewer`, không bao giờ kéo code của ứng dụng khác hay kéo GUI vào bản headless/CLI.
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
