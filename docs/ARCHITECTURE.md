# Kiến trúc Photon Image Suite (`ARCHITECTURE.md`)

> Phiên bản `0.1.9-dev` · Cập nhật 2026-12-04, đối chiếu trực tiếp `Cargo.toml` và mã nguồn.
>
> **Đính chính so với bản tài liệu cũ**: L1 (`fw-*`) và L2 (`comp-*`) **nằm ngay trong repo này**
> (`crates/framework/`, `crates/components/`) dưới dạng `path` dependency. Repository
> [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework) là bản song song đang
> được tách dần; ranh giới phụ thuộc vẫn được giữ nghiêm để việc tách không phá vỡ L3.

---

## 1. Mô hình 3 tầng

```text
L3  apps/          image-viewer · image-manager · image-editor        (6 crate mỗi app)
     ▲ chỉ phụ thuộc xuống, không bao giờ ngược lên
L2  components/    comp-image · comp-dir-scan · comp-open
                   comp-egui-viewport · comp-egui-kit
     ▲
L1  framework/     fw-protocol · fw-storage · fw-runtime · fw-observe
                   fw-ipc · fw-cli · fw-mcp · fw-shell · fw-automation
```

### 1.1 L1 — Hạ tầng miền-agnostic (9 crate, 0% GUI)

| Crate | Trách nhiệm | Thành phần chính |
|---|---|---|
| `fw-protocol` | Hợp đồng wire ổn định | `Envelope`, `PROTOCOL_VERSION`, `ClientKind`, `ProtocolError`, `CapabilitySet`, DTO plugin |
| `fw-storage` | Danh tính & đường dẫn | `AppBranding`, `AppIdentity`, `Profile`, `AppPaths`, `runtime_home`, `data_home`, `write_*_atomically`, `RecentItemsFile` |
| `fw-runtime` | Actor đơn tiến trình | `AppCore`, dispatch/query, journal hook, replay |
| `fw-observe` | Quan sát | logging (`tracing`), milestones khởi động, `DebugRequest/Response`, `WindowControl*`, `ResizeUnit` |
| `fw-ipc` | Vận chuyển | `IpcRequest`, `IpcResponse`, `send_once_timeout`, server lắng nghe unix socket / named pipe |
| `fw-cli` | Tiện ích CLI | `McpServerConfig`, `McpToolDef`, `serve_mcp_stdio`, `print_json`, `window_resize_tool_def` |
| `fw-mcp` | Unified Code Mode MCP | binary `photon-mcp` (3 tools: `photon_search`, `photon_execute` sandbox Rhai, `photon_screenshot`), `0%` L2/L3/GUI/decoder |
| `fw-shell` | Vòng đời process | `LaunchLock` (`flock`), `InstanceRecord`, `discover_live_instances`, `PluginRegistry`, `fw_shell::child` |
| `fw-automation` | Scenario engine | `ScenarioFile`, `ScenarioStep::{Dispatch, QueryAssert, WaitStatus, Screenshot, ResizeWindow, WindowControl}` |

### 1.2 L2 — Thư viện dùng chung (5 crate)

| Crate | 0% GUI? | Trách nhiệm |
|---|---|---|
| `comp-image` | Có | decode 21 nhóm định dạng, container `.cbz`/`.zip`/`.pdf`, `.ora` round-trip, `.psd` stack, `DecodeBudget` 3-tier, `ColorAdjustParams`/`ColorAdjustLut`, `ThumbnailDiskCache` (QOI `.phth`), lazy `dlopen` libheif/libjpeg-turbo |
| `comp-dir-scan` | Có | quét `name-first` theo lô, **0 eager `stat()`**, phân loại `SSD/HDD/FUSE/Network`, `browser`, `fs_ops` |
| `comp-open` | Có | bảng MIME/định dạng duy nhất, `VirtualEntryRef` (`photon-zip://`, `photon-pdf://`), magic sniffer, giải mã `file://` |
| `comp-egui-viewport` | Có | transform/fit DPI, `TiledViewportPool` (512×512 + guard border), `ThumbnailTexturePool`, `compute_scroll_zoom_factor` (FPS-invariant), layout Dual/Manhwa, `WindowCommandController` |
| `comp-egui-kit` | Có | theme & token, DPI chống double-scaling, font nhúng Noto, icon vector+SVG, widgets, `sidebar`, `dialogs`, `size_binding`, `size_presets`, `plugin_ui` |

`comp-egui-viewport`/`comp-egui-kit` phụ thuộc `egui` (toolkit) nhưng **không** kéo `eframe`/`winit`,
nên vẫn dùng được từ headless. Cổng `check_deps.py` xếp chúng vào nhóm cấm với `*-core`/`*-cli`.

### 1.3 L3 — 6 crate mỗi app

| Crate | Vai trò | Đặc điểm bắt buộc |
|---|---|---|
| `*-protocol` | DTO, command, query, config, ui_state | không `tokio`, không `fw-runtime` |
| `*-core` | nghiệp vụ thuần | 0% GUI; dùng `comp-image`, `comp-dir-scan`, `fw-*` |
| `*-host` | IPC server + actor wiring | dùng `fw-ipc`, `fw-runtime`; 0% GUI |
| `*-headless` | entry point một lần | 0% GUI; tái dùng `core`/`host` |
| `*-cli` (`*ctl`) | điều khiển CLI qua IPC | 0% GUI, 0% decoder, 0% `fw-runtime`/`core`/`host`/`rhai` |
| `*-gui` | giao diện `eframe` | được dùng tất cả |

---

## 2. Cổng kiểm tra ranh giới (`scripts/check_deps.py`)

Không chỉ đọc `Cargo.toml` trực tiếp mà chạy `cargo tree -e normal,build` cho **từng** package rồi
kiểm tra bao đóng phụ thuộc bắc cầu:

1. **`*-protocol`, `*-core`, `*-host`, `*-headless`** → cấm `FORBIDDEN_GUI_CRATES`:
   `egui`, `eframe`, `epaint`, `egui-*`, `egui_system_font_provider`, `fontique`, `rfd`,
   `comp-egui-kit`, `comp-egui-viewport`, `winit`, `glow`, `glutin*`, `wgpu`, `iced*`,
   `wayland-client`, `x11rb`, `x11-dl`, cùng mọi `*-gui` khác.
2. **`*-cli`** → cấm thêm `FORBIDDEN_IMAGE_CRATES` (`image`, `png`, `comp-image`, `jxl-oxide`,
   `resvg`, `usvg`, `psd`) và `fw-runtime`, `rhai`, `*-core`, `*-host`, `*-gui`.
3. **`fw-mcp`** → cấm `FORBIDDEN_GUI_CRATES`, `FORBIDDEN_IMAGE_CRATES`, `fw-runtime`, toàn bộ L2
   (`comp-*`), và toàn bộ L3 (`crates/apps/*`).

Fail = exit 1 kèm danh sách crate vi phạm. Chạy trong `just check` và CI.

---

## 3. Luồng thực thi

```text
                 ┌──────────────────────────── phía ngoài ─────────────────────────────┐
GUI (eframe)     │  CLI (*ctl)                    Scenario (fw-automation)   MCP (stdio) │
     │           └──────┬──────────────────────────────┬──────────────────────┬───────┘
     │                  │ IPC (unix socket / pipe)     │ IPC                  │ IPC
     ▼                  ▼                              ▼                      ▼
 ┌───────────────── host (fw-ipc server) ───────────────────────────────────────────┐
 │                        │                        │                     │          │
 │                   AppCore actor ──► dispatch/query         journal (JSONL)       │
 │                        │                                                   │
 │                        ├──► decode (comp-image)                            │
 │                        ├──► scan (comp-dir-scan)                           │
 │                        ├──► edit stack (viewer-core / editor-core)        │
 │                        └──► plugin host (viewer-core::plugin_host)       │
 └──────────────────────────────────────────────────────────────────────────────────┘
                              │ events (state, generation)
                              ▼
                        GUI repaint-on-demand
```

Nguyên tắc: mọi nguồn lệnh đi **cùng** một `AppCore`. Không có đường thực thi song song, nên hành
vi qua CLI, MCP, scenario và thao tác tay luôn nhất quán và đều đi vào journal.

---

## 4. Các cơ chế cốt lõi

### 4.1 Zero-Wait mở ảnh (Viewer)

- Mở 1 tệp: giải mã **ngay** ở foreground với `ItemId` ổn định; không chờ quét thư mục.
- Quét thư mục cha chạy nền theo `collection_epoch` rồi **hợp nhất** danh sách quanh `ItemId` đang
  xem, không giải mã lại, không giật zoom/pan.
- `OpenFiles` với danh sách tường minh giữ nguyên danh sách, không quét thêm.

### 4.2 `VolumeIoGate` (Adaptive I/O)

Ngân sách I/O theo **thiết bị** (`volume_id`):

| Loại thiết bị | Chế độ | Hành vi |
|---|---|---|
| `tmpfs`, SSD | `Fast` | 1 slot foreground + prefetch 1 ảnh kế + 2 worker thumbnail |
| HDD (`ROTA=1`), NTFS, FUSE, Network, Unknown | `Conservative` | nền giới hạn 1, tắt prefetch, hoãn scan/thumbnail khi foreground đang đọc |

Foreground luôn có 1 slot riêng kiểu **latest-wins**; thông tin thiết bị được cache theo thư mục cha.

### 4.3 Decode 3 tầng

| Tầng | Điều kiện | Cách render |
|---|---|---|
| `SingleTexture` | ảnh vừa `gpu_single_tex_max_edge` | 1 texture + mipmap phần cứng |
| `TiledLod` | ảnh lớn nhưng vừa `ram_budget_mib` | pyramid 512×512, `glTexSubImage2D` chỉ tile trong vùng nhìn |
| `StreamedOverview` | ảnh vượt budget | đọc theo dải `O(width)`, overview giảm mức, RSS bounded |

Với định dạng nén khối phức tạp (WebP/AVIF/JXL/EXR) vượt budget, hệ thống trả lỗi có cấu trúc
`RamBudgetExceeded` thay vì downscale ngầm/OOM.

### 4.4 Filmstrip ảo hoá

- Mặc định **OFF** → 0 B RAM/VRAM.
- Khi bật: `ScrollArea::show_viewport` chỉ dựng ô đang thấy (`O(visible)`).
- RAM LRU `32 MiB` + GPU LRU `32 MiB`, tối đa **3** upload texture/frame, xoá sạch VRAM khi ẩn.
- Negative cache 15 s cho ảnh lỗi; huỷ hợp tác qua `visibility_epoch` / `collection_epoch`.

### 4.5 Editor: sparse CoW tiles

- Mỗi Raster layer là `TiledSurface` (tile `256×256` RGBA8) **thưa**: layer trống trên canvas
  `16384×16384` cấp phát **0 tile / 0 B**.
- `DuplicateLayer` nhân bản con trỏ `Arc` (0 byte pixel); chỉ tách tile khi ghi (copy-on-write).
- `TiledMask` (alpha tile 256×256), liên kết/ngắt liên kết mask, clipping chain.
- 7 chế độ hoà trộn W3C Straight-RGBA8: Normal, Multiply, Screen, Overlay, Darken, Lighten, Difference.
- Undo/redo dùng `TilePixelDelta` + `gesture_id` để gộp thao tác kéo liên tục thành một bước.

Selection của object và node nằm trong `editor-gui` và có phạm vi theo document. Định danh
vector item mang cả layer và item ID. `VectorPathNodeRef` bổ sung chỉ số lệnh path và slot
anchor hoặc tay nắm Bézier. `editor-core` áp dụng `MoveVectorPathNodes` xuyên layer bằng một
batch lịch sử. Các cập nhật liên tiếp cùng `gesture_id` giữ trạng thái trước lần kéo để Undo
khôi phục cả path lẫn shape tham số nếu có chuyển đổi.

### 4.6 Compositor ngoài luồng & Tối ưu Ảnh Lớn (8K–16K+)

```text
UI thread  ──(read-first dirty probe, stale GPU mark)──►  CompositorWorker
   ▲                                                           │
   │                                                           ├─ DocumentRenderSnapshot (< 0.1 ms read lock, 0 pixel copy)
   │                                                           ├─ TileMipCache (lazy incremental LOD 1..7, rayon par_iter)
   │                                                           ├─ CpuCompositeCache (O(1) LRU, 3-Tier Below/Active/Above)
   └──(time-budgeted upload <= 3ms / <= 12 tiles, repaint)─────┘
                                                               │
                                                          GPU 512×512 tiles
                                                          (510 + 1 px guard border, stale-until-ready)
```

- **Lock-free snapshot & cooperative cancel**: `CompositorWorker` chỉ giữ `doc_store.read()` `< 0.1 ms` để clone refcount `Arc` (`DocumentRenderSnapshot`), sau đó nhả lock ngay và kiểm tra `CancelToken` (`latest_epoch`) trước mỗi tile `256×256`.
- **Tile-aligned blitting & LOD-native compositing**: `blend.rs` blit trực tiếp theo scanline (0 `HashMap` lookup trong vòng lặp pixel, fast-path `BlendMode::Normal`); `pyramid.rs` (`TileMipCache`) dựng mipmap lười/cục bộ theo content-address `(ptr_id, revision)` và composite song song (`rayon`) trực tiếp tại `LOD k` (Overview 16K chỉ blend `<= 16` tiles thay vì `4096`).
- **3-Tier Layer Projection Cache**: với tài liệu `>= 3` layer, cache sẵn tầng `Below` (`0..group_start`) và `Above` (khi toàn bộ tầng trên là `BlendMode::Normal`) tôn trọng biên clipping chain.
- **Chống nháy & 2-phase scheduling**: `TiledViewportPool::mark_canvas_rect_stale` giữ tile GPU cũ tới khi tile mới ghi đè in-place (`glTexSubImage2D`); trong pha tương tác (`MoveLayer`) chỉ ưu tiên visible tiles tại `active_lod` và trì hoãn prefetch ring / off-LOD overview tới khi thả chuột.
- Chỉ gọi repaint khi có kết quả hoặc chạm ngưỡng upload → **0 idle GPU upload**. Lọc `Linear` < 4.0×, `Nearest` ≥ 4.0×; không cộng dồn alpha giữa overview và tile chi tiết.

### 4.7 Persistence an toàn

| Thao tác | Cơ chế |
|---|---|
| Ghi tệp | `.tmp` rồi `rename` nguyên tử; bản cũ thành `.bak` |
| `.ora` | `mimetype` Stored đầu tiên, `stack.xml` lồng `<stack>`, `data/layer_*.png` crop thưa (`1×1` cho layer trống), `mergedimage.png` stream, `Thumbnails/thumbnail.png ≤ 256×256`, metadata `photon:*` bảo toàn mask/clipping |
| `.psd` | `decode_psd_stack` bọc `catch_unwind` |
| Export phẳng | `flatten_confirmation_required` — không silent flatten |
| Ghi đè nguồn | `cannot_overwrite_source` |

### 4.8 Nguồn cấu hình: một chiều, có sanitize

`config.json` được đọc đúng 1 lần lúc khởi động, đi qua `sanitized()` (clamp mọi bound, nâng
`version`), rồi chỉ đọc từ memory. Ghi lại chỉ khi người dùng bấm Apply/OK. `ui_state.json` tách
riêng, chỉ ghi khi đóng app nếu `remember_ui_state`.

---

## 5. Cách ly danh tính: `(app_id, profile, instance)`

| Thành phần | Ảnh hưởng |
|---|---|
| `AppBranding` | `prod_app_id`, `dev_app_id`, `sandbox_app_id`, `dir_name`, `env_prefix` |
| `Profile` | `Prod` / `Dev` / `Sandbox(root)` — quyết định hậu tố `-dev` và gốc dữ liệu |
| `AppIdentity` | ghép 3 thứ trên + `instance_id` (sanitize `[a-zA-Z0-9._-]`, ≤ 64 ký tự) |
| `AppPaths` | suy ra config / state / cache / runtime / socket từ `AppIdentity` |

Nhờ vậy Prod và Dev chạy song song với socket, config, log, icon taskbar tách biệt hoàn toàn.
Chi tiết đường dẫn: [`CONFIG.md`](CONFIG.md).

---

## 6. DPI & font (chống double-scaling)

`comp-egui-kit::dpi` giữ 4 bất biến:

1. **Không** nhân `native_pixels_per_point`, `GDK_SCALE`, `Xft.dpi/96` vào `ctx.set_zoom_factor(...)`
   → `effective_zoom_factor == user_ui_scale`.
2. Trên X11 và Windows: `os_text_scale = 1.0` cố định.
3. Trên GNOME Wayland thuần: chỉ áp `text-scaling-factor` khi nó **chưa** bị gộp vào
   `native_pixels_per_point`.
4. Không tích luỹ `Style.text_styles` qua các frame.

Font: mặc định `FontSourcePolicy::BuiltinNotoOnly` (chỉ nhúng `NotoSans-Regular.ttf`) → **0 lượt
mở font hệ thống** lúc khởi động. `CustomFontFiles` có sẵn cho người dùng muốn font riêng.

---

## 7. Plugin engine khái quát (Declarative Host & Viewer-exclusive Plugins)

```text
plugin.json (L1 schema: apps, hooks, params, models, contributions)
        │
        ▼ (lọc target_app qua PluginSettingsHost::new_for_app & PluginExtensionCatalog)
Viewer core / GUI                plugin process (NDJSON over stdio, schema_version=1)
─────────────────                ──────────────────────────────────────────────────
region_select / whole-image
  → PNG snapshot (<= 8192 px)
  → PluginRequest::InvokeAction ─► stdin:  { hook, action_id, panel_id, params, context }
                                   stdout: progress / action_result { notice, region_result } / error
  ◄───────────────────────────────
render_plugin_panel_body (L2) + RegionOverlay (không bake pixel)
journal: PluginActionJournalEntry -> checksum FNV-1a 64 trên descriptor
```

- **Cô lập theo `target_app`**: `PluginSettingsHost::new_for_app` và `PluginHost` lọc trường `apps` trong `plugin.json`; plugin Viewer-only (`"apps": ["viewer"]` như `plugins/ocr-translate/`) chỉ khả dụng ở Viewer và bị đánh dấu incompatible tại Manager/Editor. Các plugin đa ứng dụng (`plugins/dewatermark/`, `plugins/rembg/`) hỗ trợ thêm `reload_active_file` (ghi đè `.bak` + reload tại chỗ) và `auto_open_output` (Save Alongside tự mở file mới) trong `PluginActionResult`.
- **0% hardcode OCR/Translate ở Viewer**: sidebar panel, quick action toolbar, context menu, menu tuỳ chọn (`panel_options`), điều kiện tham số (`enabled_when`/`visible_when`), nút swap (`swap_with`), danh sách engine từ models (`options_from_models`) đều suy xuất từ manifest qua `comp_egui_kit::render_plugin_panel_body`.
- **Registry lazy**: `catalog() == None` lúc boot; không quét thư mục, không đọc manifest, không spawn.
- **Bảo vệ đường dẫn nguồn**: snapshot cho entry ảo (`.cbz`/`.zip`/`.pdf`) hoặc khi chưa cấp `photon.cap.file_path.v1` không bao giờ truyền `file_paths`; snapshot tạm được prune sau 10 phút; `content_generation` guard tránh stale write.

---

## 8. Build, cài đặt & kênh Dev

Chi tiết lệnh: [`README.dev.md`](../README.dev.md) §2.

| Kênh | Binary | Profile | Config | Icon |
|---|---|---|---|---|
| Prod | `photon-image-viewer` | `prod` | `~/.config/photon-image-viewer/` | nhãn thường |
| Dev | `photon-image-viewer-dev` | `dev` | `~/.config/photon-image-viewer-dev/` | nhãn `DEV` |
| Sandbox | `target/debug/photon-image-viewer` + `--sandbox-dir` | `sandbox` | `<sandbox>/…` | — |

`install-dev` mặc định dùng `--link`: wrapper là shell script `exec` trỏ `target/debug/<bin>`, nên
mỗi lần `cargo build` là bản Dev cập nhật ngay, không cần cài lại (xem `just relink-dev`).

---

## 9. CI

`.github/workflows/ci.yml` chạy 2 job:

**`linux-check`** (`ubuntu-24.04`)
1. `python3 scripts/check_deps.py`
2. `cargo fmt --all -- --check`
3. `cargo clippy --locked --workspace --all-targets -- -D warnings`
4. `cargo test --locked --workspace`
5. `python3 scripts/app.py build all --role headless`
6. Smoke CLI offline (`formats`, `config init`, `config validate`) cho cả 3 app

**`windows-core-cli-check`** (`windows-latest`)
- `cargo check`/`cargo test` cho 9 crate `{viewer,manager,editor}-{protocol,core,cli}`.
- `*-{host,gui,headless}` chờ `fw_ipc::server` hỗ trợ `not(unix)` (mục T10 trong kế hoạch nợ).

---

## 10. Giới hạn đã biết

1. GNOME Shell thật và Windows native GUI **chưa** kiểm chứng trực tiếp.
2. Một số script verify GUI phụ thuộc cửa sổ đủ lớn; trên VM bị WM thu nhỏ có thể fail do
   toolbar auto-hide — là giới hạn môi trường, không phải hồi quy.
3. `comp-image` cố ý trả `RamBudgetExceeded` thay vì tự downscale với định dạng nén khối lớn.
4. Trong Editor, `Move`, `Hand`, `Zoom`, nhóm `Selection` (`Marquee`, `Lasso`, `Magic Wand`) và (trên working tree) `Crop`, `Brush`, `Eraser`, `Eyedropper` đã hoạt động; chỉ `Gradient`, `Text`, `Shape` còn vô hiệu (`docs/plans/technical-debt-and-remaining-work.md`, mục T7). Kế hoạch Transform (`Ctrl+T`) xem `docs/plans/editor-transform-plan.md`.
