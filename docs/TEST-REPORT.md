# Báo cáo Kiểm thử, Đồ thị Phụ thuộc & Đối chiếu Benchmark (`TEST-REPORT.md`)

> **Ghi chú giai đoạn**: Báo cáo tổng hợp kết quả kiểm thử hồi quy từ **Phase 1 → Phase 10 (`0.1.7-dev`)** trên cùng máy kiểm chứng KDE Plasma Wayland (`Native PPP = 1.25`) và X11 via Xwayland (`DISPLAY=:0`). Quy ước kiểm chứng thường nhật sử dụng **bản `dev` (`target/debug`)**; bản `--release` chỉ build và benchmark khi có yêu cầu phát hành.
>
> **Cập nhật 2026-12-01**: L1 (`fw-*`) và L2 (`comp-*`) nay nằm **trong repo này** (`crates/framework/`, `crates/components/`) dưới dạng `path` dependency — `Cargo.lock` **không** còn tham chiếu `photon-framework`. Các dòng "Git dependency" / hashtag commit framework trong các mục §1–§11 dưới đây là **bản ghi lịch sử** của thời kỳ tách repo, giữ nguyên để tham chiếu. Baseline hiện tại: xem §12.
>
> **Đổi tên trong lịch sử**: app từng có tên `image-browser` (`photon-image-browser*`, script `verify_phase7_browser.py`) nay là **`image-manager`** (`photon-image-manager*`, script `verify_phase7_manager.py`). Các dòng §1–§11 vẫn dùng tên cũ — đọc là tương đương.

## 1. Môi trường Máy & Phần cứng Lưu trữ Kiểm chứng
- **Kho nguồn tham chiếu (`/mnt/sdd-data/Projects/photon`, symlink `~/Projects/photon`)**: cột mốc lúc ghi = commit `8422969d`; `main` hiện tại = `9603a72`.
- **Hệ điều hành & Hiển thị**: Arch Linux `x86_64` (`Linux 7.3.6-arch1-1`), KDE Plasma Wayland (`Native PPP = 1.25`).
- **Toolchain & Stack**: `rustc 1.100.0` (`edition = "2024"`), `egui 0.37.0` + `eframe 0.37.0` (`Glow`), `strace 7.3`, `just 1.59.0`, `libheif.so.1` (`1.23.7`).
- **Ma trận ổ đĩa vật lý thật trên máy**:
  1. `/tmp` — `tmpfs` (RAM)
  2. `/mnt/sdd-data` (`/dev/sdb3`, `ROTA=0`) — **SSD vật lý (`ext4`)**
  3. `/mnt/hdd-data-2` (`/dev/sda2`, `ROTA=1`) — **HDD cơ học quay đĩa thật (`ext4`)**
  4. `/mnt/hdd-data` (`/dev/sda1`, `ROTA=1`) — **HDD cơ học quay đĩa thật (`ntfs`)**

---

## 2. Kết quả Toàn Bộ Cổng Kiểm Tra Hồi Quy Phase 5 (`19` Crates, Bản `dev`)

| Lệnh kiểm tra | Exit Code | Kết quả |
|---|---|---|
| `python3 scripts/check_deps.py` | `0` | **PASS** — 8 crate L1 (0 GUI/decoder/`png`/app); 5 crate L2 (`comp-image`, `comp-dir-scan`, `comp-open`, `comp-egui-viewport`, `comp-egui-kit` — 0 L1/L3; `comp-egui-viewport` 0 `comp-image`); `viewer-headless` 0 GUI; `viewer-cli` 0 GUI/decoder/`fw-runtime` |
| `cargo fmt --all -- --check` | `0` | **PASS** |
| `cargo clippy --workspace --all-targets -- -D warnings` | `0` | **PASS** (0 cảnh báo trên toàn bộ 19 crate) |
| `cargo test --workspace && cargo test -p fw-ipc --features server` | `0` | **PASS** (đã bổ sung test `NotoSans` Unicode/VN, `paint_modal_lock_scrim`, `compute_startup_window_fit`, `comp-open` URI/magic `ftyp`, `comp-image` multi-format & `dimensions_exceeded`) |
| `python3 scripts/bump_version.py --self-test` | `0` | **PASS** (`13/13` kịch bản chuyển bậc `0.1.0-dev -> 0.9.9-dev -> 0.1.0-alpha -> 0.1.0-beta`, chặn nhảy `1.0.0`) |
| `python3 scripts/verify_e2e_and_bench.py` | `0` | **PASS** (Scenarios A, B, C, D + 9 fault checks + 8 MCP tools + 10-run release benchmarks) |
| `python3 scripts/verify_phase4_open_and_formats.py` | `0` | **PASS** (`21` nhóm định dạng/`61` đuôi/`48` MIME, `strace` 0 OS font opens & `libheif_loaded_during_png_open=false`, giải mã & Filmstrip `AVIF/HEIC/PNG/SVG/TIFF/WebP`, `MultiWindow` `win-2`, `--reuse-window` IPC `3.41 ms`, `AutoFit` ảnh `4800×3200` -> `1258×918 px`, `relink-dev 94.29 ms`) |

---

## 3. Bằng chứng Kỹ thuật Trọng tâm của Phase 4

1. **Bằng chứng `strace` (0 Font Cache OS & 0 Eager `libheif`)**:
   - Khi mở ảnh PNG với cửa sổ GUI thật, `os_font_cache_opens = 0` và `libheif_loaded_during_png_open = false` (chỉ `dlopen("libheif.so.1")` khi thực sự mở `.heic`).
2. **Đa định dạng, URI Tiếng Việt, Đa Cửa sổ & `AutoFit`**:
   - Screenshot [`artifacts/verified_phase4_noto_multiformat.png`](../artifacts/verified_phase4_noto_multiformat.png): `02_Ảnh_HEIC.heic` (`420×280`) hiển thị qua lazy `libheif.so.1`, thanh Filmstrip dưới hiển thị sắc nét `WebP`, `HEIC`, `SVG`, `AVIF`, `TIFF`, `PNG` cùng chữ `Noto Sans` tiếng Việt đầy đủ dấu.
   - Mở ảnh `4800×3200` (`3:2`) tự co cửa sổ startup về **`1258 × 918 px`** (`1006 × 734 pt` trên màn `1920×1080` `1.25×` DPI — vừa vặn không tràn mép).
   - Mở đồng thời cửa sổ thứ 2 tự cấp slot **`win-2`** (`MultiWindow` mặc định); thử nghiệm `--reuse-window` chuyển tiếp tệp vào cửa sổ đang mở trong **`3.41 ms`**.

---

## 4. Đối chiếu Hiệu năng 10 Vòng Chạy Release: Phase 3 vs Phase 4 (`0.1.1-dev`)

### 4.1 Kích thước Binary (`target/release`, `strip = "symbols"`, `lto = "thin"`)
| Binary | Phase 3 (`0.1.0-dev`) | Phase 4 (`0.1.1-dev`) | Ghi chú |
|---|---:|---:|---|
| `photon-image-viewerctl` (`viewer-cli`) | `2.30 MiB` (`2,413,072 B`) | **`2.41 MiB`** (`2,529,408 B`) | Bổ sung `comp-open`, `formats`, `recent`, vẫn nhẹ **11.7×** so với `photonctl` cũ (`29.6 MiB`) |
| `photon-image-viewer-headless` | `4.18 MiB` (`4,385,352 B`) | **`12.87 MiB`** (`13,496,960 B`) | Gộp bộ codec thuần Rust mở rộng (`jxl-oxide`, `resvg/usvg`, `avif-native`/`dav1d`, `exr`, `psd`, `tiff`), **0% GUI** |
| `photon-image-viewer` (`viewer-gui`) | `13.58 MiB` (`14,239,648 B`) | **`22.36 MiB`** (`23,448,464 B`) | Gỡ `fontique`/`egui_system_font_provider` + `default_fonts` (`-1.5 MiB`), gộp bộ codec đa định dạng |

### 4.2 Độ trễ Khởi động & Peak RSS (Median qua 10 lần chạy Warm)
| Chỉ số | Headless P3 | Headless P4 | GUI (`glow`) P3 | GUI (`glow`) P4 | Đánh giá |
|---|---:|---:|---:|---:|---|
| `core_ready_ms` | 1.98 ms | 2.22 ms | 2.32 ms | **2.34 ms** | Giữ nguyên tốc độ khởi động siêu nhanh |
| `control_ready_ms` | 2.16 ms | 2.46 ms | 2.48 ms | **2.62 ms** | Sẵn sàng IPC `< 3 ms` |
| `content_ready_ms` | 3.04 ms | 3.30 ms | 3.76 ms | **3.67 ms** | Nhanh hơn/tương đương |
| `gui_frame_ready_ms` | — | — | 60.77 ms | **61.47 ms** | Vẽ frame đầu tiên ~61 ms dù thêm codec, URI & AutoFit |
| **Peak RSS (`ru_maxrss`)** | 24.13 MiB | 25.36 MiB | 80.59 MiB | **`76.71 MiB`** | **Giảm `-3.88 MiB` RSS trên GUI** nhờ bỏ OS font cache (`fontique`) |

---

## 5. Kết quả Benchmark Ma Trận Lưu Trữ Vật Lý Thật (`N = 1 .. 10.000` ảnh, Median 3 vòng/điểm)

| Môi trường Lưu trữ Thật (`VolumeIoGate` tự dò) | Cỡ thư mục `N` | Strip OFF: `content_ready` / `gui_frame` | Strip ON: `content_ready` / `gui_frame` | Quét xong `N` tệp (`scan_settled`) | Hiện đủ Visible Thumbs (`strip_on`) | Peak RSS (OFF / ON) |
|---|---:|---:|---:|---:|---:|---:|
| **`tmpfs`** (`/tmp` → `fast`) | `1` | `3.98 ms` / `61.67 ms` | `4.63 ms` / `67.81 ms` | `76.7 ms` | `148.7 ms` | `76.7` / `80.9 MiB` |
| **`tmpfs`** (`/tmp` → `fast`) | `10,000` | **`2.97 ms`** / `61.23 ms` | **`3.51 ms`** / `69.63 ms` | `97.7 ms` | `229.7 ms` | `82.6` / `88.2 MiB` |
| **SSD `ext4`** (`/mnt/sdd-data`, `ROTA=0` → `fast`) | `1` | `3.37 ms` / `57.59 ms` | `3.65 ms` / `60.73 ms` | `75.3 ms` | `130.6 ms` | `76.3` / `81.7 MiB` |
| **SSD `ext4`** (`/mnt/sdd-data`, `ROTA=0` → `fast`) | `1,000` | `3.90 ms` / `61.65 ms` | `3.36 ms` / `61.97 ms` | `77.6 ms` | `227.4 ms` | `79.6` / `82.9 MiB` |
| **SSD `ext4`** (`/mnt/sdd-data`, `ROTA=0` → `fast`) | `10,000` | **`3.07 ms`** / `61.55 ms` | **`3.36 ms`** / `64.40 ms` | **`92.3 ms`** | `233.0 ms` | `83.3` / `89.3 MiB` |
| **HDD `ext4`** (`/mnt/hdd-data-2`, `ROTA=1` → `conservative`) | `1` | `3.21 ms` / `60.21 ms` | `3.22 ms` / `58.97 ms` | `76.5 ms` | `139.0 ms` | `76.6` / `84.1 MiB` |
| **HDD `ext4`** (`/mnt/hdd-data-2`, `ROTA=1` → `conservative`) | `1,000` | `3.32 ms` / `59.40 ms` | `3.14 ms` / `64.27 ms` | `79.9 ms` | `206.9 ms` | `77.2` / `82.1 MiB` |
| **HDD `ext4`** (`/mnt/hdd-data-2`, `ROTA=1` → `conservative`) | `10,000` | **`3.65 ms`** / `60.39 ms` | **`3.44 ms`** / `64.88 ms` | **`89.5 ms`** | `228.1 ms` | `83.3` / `88.9 MiB` |
| **HDD `ntfs`** (`/mnt/hdd-data`, `ROTA=1` → `conservative`) | `1` | `3.45 ms` / `63.78 ms` | `3.18 ms` / `61.02 ms` | `75.9 ms` | `130.2 ms` | `76.7` / `80.8 MiB` |
| **HDD `ntfs`** (`/mnt/hdd-data`, `ROTA=1` → `conservative`) | `1,000` | `3.35 ms` / `59.03 ms` | `4.29 ms` / `62.44 ms` | `75.5 ms` | `233.0 ms` | `77.0` / `82.2 MiB` |
| **`HDD ntfs`** (`/mnt/hdd-data`, `ROTA=1` → `conservative`) | `10,000` | **`3.62 ms`** / `59.99 ms` | **`3.88 ms`** / `62.77 ms` | **`91.3 ms`** | `214.6 ms` | `83.5` / `88.7 MiB` |

*(Số liệu chi tiết đầy đủ bao gồm cả `N = 100`, `min / median / p95 / max` và `deferred_bg_admissions` được lưu tại `artifacts/phase3_storage_bench.json`.)*

---

## 6. Kết quả Phase 5 (`dev`): Ma trận Ảnh Lớn 3 Tầng, Hardware Mipmap & `AutoFit` Wayland

| Kịch bản Kiểm chứng | Chế độ Render (`render_tier`) | Overview / Pyramid | GPU Tile Pool (`<= 96 MiB`) | RSS hiện tại / Idle 1.0 s |
|---|---|---|---|---|
| **`1920 × 1080`** *(Normal HD)* | `single_texture` | `1920×1080` (`0` pyramid) | `0` tiles (`0 B`, hardware mipmap) | `191.5 MiB` (Peak `259.8 MiB`) |
| **`6000 × 4000`** *(24 MP = `96 MiB` raw)* | `tiled_lod` | `1500×1000` (`3` levels, zoom 300% LOD `0`) | `28` tiles (`28.0 MiB`, `0` seams) | Screenshot `artifacts/verified_phase5_6k_tiled.png` |
| **`20,000 × 3,000`** *(> `GL_MAX_TEXTURE_SIZE=16384`)* | `tiled_lod` | `1250×188` (`5` levels, pan & zoom 400%) | `15` tiles (`15.0 MiB`, **`15` `glTexSubImage2D` reuse**) | **`idle_frames_over_1s = 0`** (`0%` idle churn) |
| **`16,384 × 16,384`** *(268 MP = `1.07 GiB` raw)* | `streamed_overview` | `2048×2048` (`O(width)` scanline guard) | `0` tiles (`tex_cache` LRU) | **RSS `156.3 MiB`** (`artifacts/verified_phase5_huge_streamed.png`) |

Kiểm chứng căn chỉnh **`AutoFit` Startup Window Sizing trên KDE Plasma Wayland (`1920×1080`, `Scale 1.25` = `1536×864 pt`)**:
- `1920×1080` (`ar=1.78`) → `1499×918 px` (`1199.2×734.4 pt`, `canvas_ar = 1.78`)
- `2400×600` (`ar=4.00`) → `1633×550 px` (`1306.4×440.0 pt`)
- `4800×3200` (`ar=1.50`) → `1265×918 px` (`1012.0×734.4 pt`, `canvas_ar = 1.50`)
- `600×1800` (`ar=0.33`) → `950×918 px` (`760.0×734.4 pt`, sàn toolbar `760 pt`)
- `20000×3000` (`ar=6.67`) → `1633×550 px` (`1306.4×440.0 pt`)
- Bộ kiểm thử E2E Phase 1–5 (`verify_e2e_and_bench.py`, `verify_phase4_open_and_formats.py`, `verify_phase5_glow_tiled_lod.py`) chạy trên bản **`dev`**: 100% **PASS**.

---

## 7. Kết quả Phase 6 (`0.1.3-dev`, Bản `dev`): UI/UX Polish, Dialog Layout & Chế độ Manga Dual / Manhwa Vertical

| Kiểm chứng | Phương thức | Kết quả thực tế |
|---|---|---|
| **Hợp lệ phụ thuộc & Clippy & Tests toàn workspace** | `just check` | **PASS** — `19/19` crates clean, `15/15` `comp-egui-kit`, `9/9` `comp-egui-viewport`, `6/6` `comp-image`, `5/5` `viewer-gui`, `1/1` `viewer-protocol`, `fw-ipc --features server` |
| **Toolbar thông minh, Refresh & Layout 3 vùng** | `verify_phase6_ux_reader_modes.py` + `ui-tree` | **PASS** — Khởi động `overflow=0`; strip chạy trái→phải đúng `quick_actions.active` (`Refresh (F5) \| Zoom \| Flip \| Back/Fullscreen/Next \| Rotate \| View Mode Group \| [Spring] \| Filmstrip/Color/Inspector \| Edit/Back`), `Open File` là item thường đầu nhóm 1, `Settings` luôn sát mép phải; thu hẹp giữ nguyên `Back`/`Fullscreen`/`Next` |
| **Auto-Hide Bars, Manhwa Toolbar & `ActivateWindow` / Multi-Window** | `verify_phase6_ux_reader_modes.py` + kiểm chứng KDE Wayland | **PASS** — Zoom `4.0×` tự ẩn top toolbar & status bar; Manhwa giữ thanh top toolbar ở đầu trang (`scroll=0`) và auto-hide khi trang cuộn qua mép trên; `MultiWindow` mở tự do nhiều cửa sổ cùng ảnh; `--reuse-window` chuyển `XDG_ACTIVATION_TOKEN` (`ViewerCommand::ActivateWindow`) & `xdg_activation_v1` |
| **Borderless Sidebar (Ghim, Splitter giữa 2 Panel & Session-Only)** | `artifacts/verified_phase6_sidebar_color.png` + `verified_hotfix_sidebar_shift.png` | **PASS** — `sidebar_container` trong suốt bỏ viền ngoài (`clear_color = bg_canvas`), `inspector-panel` tự dịch lên (`y: 44.0 → 8.0 pt`) khi top toolbar ẩn; hỗ trợ **Ghim (`Pin`)**, thanh kéo **`sidebar_splitter`** giữa 2 panel (phía dưới che phía trên, double-click reset), thu gọn text `...` ở `key_value_row`, và mở lại app không giữ trạng thái mở panel/filmstrip |
| **Dialog kéo/resize/tự thu gọn & neo chuyển tab** | Unit tests `custom.rs` + `artifacts/verified_phase6_settings_dialog.png` | **PASS** — Settings dialog căn giữa chuẩn, vừa khít nội dung (`~345 pt`), có handle resize; unit test xác nhận thu về phía trên khi dư height và bung hai chiều/giữ tâm ngang khi chuyển tab |
| **Dual View (Manga RTL/LTR) & Manhwa Strip** | `verify_phase6_ux_reader_modes.py` + screenshots `verified_phase6_dual_manga.png` & `verified_phase6_manhwa_strip.png` | **PASS** — Trang bìa tách riêng, hai trang chân dung ghép đôi đúng thứ tự RTL (`03_page_blue` \| `02_page_red`), trang ngang hiển thị đơn; `Manhwa` cuộn dọc liên tục chuẩn (`render_tier = manhwa_strip`) |
| **Hiệu năng E2E bản `dev` (`verify_e2e_and_bench.py`)** | `10` runs headless & Glow | Headless Peak RSS `22.72 MiB`, GUI Peak RSS `77.45 MiB`, `content_ready 7.08 ms`, `gui_frame_ready 114.86 ms`, `--reuse-window 6.57 ms`, `os_font_cache_opens = 0`, `libheif_loaded_during_png_open = false` |

---

## 8. Kết quả Phase 7 (`0.1.4-dev`, Bản `dev`): `photon-image-browser`, Sidebar Header Polish & Viewer Viewport Background

| Kiểm chứng | Phương thức | Kết quả thực tế |
|---|---|---|
| **Cổng phụ thuộc, Clippy & Workspace Tests (25 crates)** | `just check` | **PASS** — `8` L1 + `5` L2 + `12` L3 (`viewer-*`, `browser-*`) đạt chuẩn isolation (`0` warning Clippy `-D warnings`, gồm `26/26` `comp-egui-kit` unit tests cho HSV `color_picker_dialog`, `preset_color_dropdown` + `Checkerboard` batched `Mesh`, `dual_list_organizer`, `floating_panel`, `setting_toggle_row` flush-right & `setting_row` căn lề 2 cột, `6/6` `viewer-gui`, cùng `fw-ipc --features server`) |
| **Browser Headless, Replay & E2E GUI (`verify_phase7_browser.py`)** | `photon-image-browser-headless` + `photon-image-browser` + `photon-image-browserctl` | **PASS** — Journal replay `0` divergences (`Headless 12.11 MiB`, `GUI 84.20 MiB`), **QOI `.phth` disk cache (`11` files)**, RAM/GPU thumb cache (`5` / `5`), filter `gap_y` compact, nút `20×20` `/` trên titlebar Explorer (`btn-explorer-root-toggle`) & **ghim Quick Access (`Favorites_Album`) bền vững qua restart GUI** |
| **Giao diện Browser (`Menu Bar + Quick Actions`, `[Grid\|List\|Details]`, `Appearance & Settings`, Grid Settings)** | `ui-tree` + Screenshots `verified_phase7_browser_{grid,list,details,menu,filter,settings}.png` | **PASS** — Menu bar sát mép trên (`Open Folder` đầu cụm Quick Actions với icon mới, không `Fullscreen` dư), nút phải mở menu **`Appearance & Settings`**, `[Grid\|List\|Details]` liền khối có viền + separator, Address Bar 1 dòng (`btn-header-overflow`), Settings 4 tab Grid 2 cột thẳng mép trái/phải (`Min Window Size`, Office **`dual_list_organizer` Quick Actions** 2 cột dọc chuẩn, chỉ resize góc dưới bên phải & bấm ngoài không làm mờ UI), sidebar hỗ trợ **Float/Dock** |
| **Viewer Hồi Quy, Floating Panels, Color Picker, Overlay Filmstrip & E2E Benchmark** | `verify_phase6_ux_reader_modes.py` + `verify_e2e_and_bench.py` (`verified_phase6_{sidebar_color,settings_dialog}.png`) | **PASS** — Toàn bộ kịch bản Reader/Floating Panels/E2E (`scenario_a_c`, `scenario_b`, `scenario_d` 9 faults, Headless RSS **`22.71 MiB`**, GUI RSS **`78.25 MiB`**, `gui_frame_ready 70.76 ms`) pass; **Image Inspector** & **Color & Light** mặc định dạng **Floating Panel** (ẩn `↑`/`↓`, kéo tiêu đề & resize góc dưới phải), Quick Toolbar dùng **`Spring`** co giãn thay cho **`Float Left \| Center \| Right`** (đã bỏ cùng **`show_left_open`**), **`OpenFile`/`OpenFolder`** là item thường (`Icon::OpenFile`/`Icon::FolderOpen`), **`View Mode Group`** gom 4 nút chế độ đọc, **Overlay Filmstrip**, Viewport **`Checkerboard`** & **`Custom #RRGGBB`** (`color_picker_dialog` HSV + XDG Portal `Pick`) |

---

## 9. Kết quả Phase 8 (`0.1.5-dev`, Bản `dev`): `.cbz`/`.zip`/`.pdf`, Non-PNG Streaming, Popover Toggle, Floating Panel & Quick Actions Granular

| Kiểm chứng | Phương thức | Kết quả thực tế |
|---|---|---|
| **Hợp lệ phụ thuộc, Clippy & Tests (25 crates)** | `check_deps.py` + `cargo fmt` + `clippy -D warnings` + `cargo test --workspace` + `fw-ipc --features server` | **PASS** — `0` warning toàn workspace: `28/28` `comp-egui-kit`, `10/10` `comp-egui-viewport`, `9/9` `comp-image` (gồm CBZ/ZIP, PDF zero-temp-file, PNG 16-bit + TIFF/JPEG/QOI/BMP/TGA/Farbfeld streaming), `3/3` `comp-open`, `5/5` `comp-dir-scan`, `6/6` `viewer-core` (gồm `container_pdf_opens_playlist_and_navigates_dual_and_vertical_modes`), `6/6` `viewer-gui` (gồm priority pin + ungrouped quick bar overflow), `2/2` `viewer-protocol` (legacy quick action migration), `3/3` `browser-*`, `fw-*` |
| **CBZ/ZIP & PDF Reader + Filmstrip + Color & Light (`verify_phase8_containers_and_streaming.py`)** | `photon-image-viewer` (`-dev`) + `photon-image-viewerctl` + Screenshots | **PASS** — Mở `.cbz` (`3` trang tự nhiên, bỏ qua `__MACOSX`), `status-bar` hiển thị `manga_vol1.cbz :: page2.png`, Filmstrip tạo đủ `3/3` thumbnail ảo, chuyển mượt Dual Spread (RTL) + Manhwa Strip + áp dụng `Color & Light` (`Exposure +0.25 EV`, `Contrast +18`) qua **`verified_phase8_cbz_dual_color.png`** & **`verified_phase8_cbz_manhwa.png`**; mở `.pdf` `2` trang hiển thị `spec_doc.pdf :: Page 1/2` + Filmstrip `2/2` (**`verified_phase8_pdf_dual.png`**) |
| **Non-PNG Tier-3 Streaming (`verify_phase8_containers_and_streaming.py`)** | Ảnh **`12000×12000` QOI** (`576 MiB` raw > `512 MiB` budget) | **PASS** — Mở mượt qua nhánh `render_tier = "streamed_overview"` (`2048×2048` overview, `0` OOM, screenshot **`verified_phase8_nonpng_streaming.png`**) |
| **Popover Toggle (`Appearance & Settings`) & Floating Panel Multi-Side Resize & Ungrouped Quick Actions** | Unit tests + `ui-tree` + Screenshots `verified_phase8_appearance_popover.png` & `verified_phase8_settings_quick_actions.png` | **PASS** — Ấn lần 1 mở / ấn lần 2 đóng; bật `Image Inspector` giữ popover mở & hiển thị dấu tích `✓` ở cuối bên phải (`trailing_check: true`); Settings -> Quick Actions hiển thị **24 nút tách lẻ** kèm nút **`Pin`/`PinOff`** ưu tiên giữ hiển thị; không còn khóa cứng `Prev`/`Fullscreen`/`Next` trên topbar; hồi quy `verify_e2e_and_bench.py` (`Headless 21.41 MiB`, `GUI 78.71 MiB`), `verify_phase6_ux_reader_modes.py` & `verify_phase7_browser.py` đều **PASS** |

---

## 10. Kết quả Phase 9 (`0.1.6-dev`, Bản `dev`): Photon Image Editor (`9A–9E`) & Bugfixes

### 10.1 Cổng Kiểm Tra & Golden / Regression Tests (`31` Crates)

| Kiểm chứng | Phương thức | Kết quả thực tế |
|---|---|---|
| **Cổng kiến trúc, Clippy & Toàn bộ Unit/Integration/Golden Tests** | `just check` (`check_deps.py`, `cargo fmt -- --check`, `clippy -D warnings`, `cargo test --workspace`, `fw-ipc --features server`) | **PASS** — `31` crates (`8` L1 + `5` L2 + `18` L3), **`128/128` tests PASS** across `57` suites (`0` warning): bao gồm 24 test `editor-core` (7 W3C semi-transparent & transparent-over-transparent blend goldens, layer ordering/unlinked mask/clipping chains, sparse 16K `0`-tile, CoW `Arc` detach, `TilePixelDelta` + structural Undo/Redo pixel equality, `510 px` guard-border seam, `.ora` round-trip/nested `<stack>`/`mergedimage.png`/oversized mask guard, `.psd` stack import, no-silent-flatten, traversal/symlink overwrite guard), `editor-host` journal replay (`13` records, `0` divergences), `editor-gui` (`CompositorWorker` doc-switch & revision cancellation, multi-DPI `100%/125%/150%/200%` coordinate mapping, multi-doc cache eviction), `14/14 comp-egui-viewport` (scroll-zoom FPS invariance, anti-double-compositing & `Linear`/`Nearest` at `1.33x`/`4.25x`), và `8/8 viewer-gui` (`edge_nav_zones_never_overlap_overlay_or_docked_filmstrip`) |
| **Image Editor Headless + CLI + GUI OpenGL E2E (`verify_phase9_editor.py`)** | `photon-image-editor-headless` + `photon-image-editorctl` + `photon-image-editor` (`target/debug`) | **PASS** — Cold startup Headless `core_ready 9.22 ms` / `control_ready 9.25 ms` (RSS `17.72 MiB`); GUI `core_ready 8.95 ms` / `content_ready 23.21 ms` / `control_ready 23.29 ms` / `gui_frame_ready 258.79 ms` (RSS `261.23 MiB`); `16K` empty layer `0` tiles/`0 B`; `RenameLayer` `0` compositing; pan/zoom `0` recomposites; idle `0` GPU uploads; `.ora` round-trip + `.bak` backup; `.psd` multi-layer import; flatten modal/error gate; `14`-record journal replay `0` divergences; 3 OpenGL screenshots (`artifacts/verified_phase9_editor_{workspace,zoom_pan,16k_sparse}.png`) |
| **Non-Regression `image-viewer` & `image-browser`** | `verify_e2e_and_bench.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase7_browser.py`, `verify_phase8_containers_and_streaming.py` | **PASS** — Viewer Headless median RSS `21.30 MiB` (trước Phase 9: `21.38 MiB`), GUI median RSS `78.09 MiB` (trước Phase 9: `78.69 MiB`), `content_ready 13.13 ms`, `scenario_a_c`/`b`/`d` PASS; Browser RSS `12.09 MiB` headless / `85.11 MiB` GUI, QOI `.phth` cache (`11` files) PASS; Phase 6 & Phase 8 containers/streaming PASS |
| **Kho nguồn tham chiếu (`/home/huynhat/Projects/photon`)** | `git -C /home/huynhat/Projects/photon rev-parse HEAD` & `status` | **UNCHANGED** — `8422969dab4ec73d9a2a9b1e618b84dafb8b1d31` (0 thay đổi mới) |

### 10.2 Ma Trận Benchmark `image-editor` (Bản `dev`, `artifacts/phase9_editor_bench.json`)

| Kịch bản | Kích thước | Layers (Yêu cầu / Thực tế) | Chế độ | `setup_ms` | `move_layer` IPC | `opacity_drag` (5 bước) | Tiles (`alloc` / `unique` / MiB) | Peak RSS (`VmHWM`) | Ghi chú |
|---|---|---:|---|---:|---:|---:|---|---:|---|
| `4k_dense_1` | `3840×2160` | `1 / 1` | Dense | `110.11 ms` | `5.68 ms` | `35.88 ms` | `135 / 135 / 33.75 MiB` | `77.71 MiB` | Mở 1 layer dense 4K |
| `4k_dense_10` | `3840×2160` | `10 / 10` | Dense | `1017.07 ms` | `9.44 ms` | `39.92 ms` | `1,350 / 1,350 / 337.50 MiB` | `367.69 MiB` | 10 layer dense 4K độc lập |
| `4k_dense_50` | `3840×2160` | `50 / 50` | Dense | `5043.32 ms` | `13.41 ms` | `64.39 ms` | `6,750 / 6,750 / 1,687.50 MiB` | `1,709.71 MiB` | `cpu_tile_cache_mib=512` (`2048 MiB` budget) |
| `8k_dense_1` | `7680×4320` | `1 / 1` | Dense | `390.12 ms` | `8.16 ms` | `38.52 ms` | `510 / 510 / 127.50 MiB` | `267.34 MiB` | Mở 1 layer dense 8K |
| `8k_dense_10_budget` | `7680×4320` | `10 / 8` | Dense | `4836.23 ms` | `11.39 ms` | `57.63 ms` | `4,080 / 4,080 / 1,020.00 MiB` | `1,155.47 MiB` | **Chặn `ram_budget_exceeded` ở layer 9** (`<= 1024 MiB`, 0 OOM) |
| `16k_sparse_1` | `16384×16384` | `1 / 2` | Sparse | `10.24 ms` | `6.79 ms` | `33.62 ms` | `1 / 1 / 0.25 MiB` | `14.72 MiB` | Canvas `16K` trống + patch `256×256` |
| `16k_sparse_10` | `16384×16384` | `10 / 10` | Sparse | `73.52 ms` | `6.34 ms` | `25.48 ms` | `1 / 1 / 0.25 MiB` | `14.75 MiB` | 9 layer trống = `0 B` thêm |
| `16k_sparse_50` | `16384×16384` | `50 / 50` | Sparse | `334.11 ms` | `6.91 ms` | `37.89 ms` | **`1 / 1 / 0.25 MiB`** | **`14.85 MiB`** | Tiết kiệm `204,799` tiles so với cấp phát đầy |

> **Ghi chú trung thực về `frame_time_ms` trên Editor GUI**: Vì `editor-gui` vận hành theo mô hình repaint-on-demand (`0` idle repaints khi đứng yên), thước đo `dt_ms` giữa các frame kích hoạt thưa qua IPC ghi nhận `p50 = 34.20 ms` / `p95 = 218.55 ms` phản ánh khoảng nghỉ chờ lệnh IPC giữa các frame chứ không phải thời gian render một frame liên tục ở 60 Hz; tổng thời gian mở + render 4K qua IPC đạt `88.31 ms` (`gpu_uploads_after_4k = 2`, `idle_gpu_uploads = 0`).

---

## 11. Kết quả Phase 10 (`0.1.7-dev`, Bản `dev` trực tiếp tại `tienv2i/photon`): Image Manager Refactor, Dialog Footer & Git Dependency Split

| Kiểm chứng | Phương thức | Kết quả thực tế |
|---|---|---|
| **Cổng kiến trúc, Clippy, `Cargo.lock` & Workspace Tests (`18` crates L3 + Git `photon-framework#6a437ade`)** | `just check` + `cargo check --locked --workspace --all-targets` + kiểm tra `Cargo.lock` | **PASS** — `18` L3 crates pass sạch (`0` warnings), 13 crates `fw-*`/`comp-*` khóa đúng `#6a437ade`, gồm `9/9 viewer-gui` (`settings_dialog_uses_staged_draft_and_restore_apply_ok_cancel`), `6/6 viewer-core`, `2/2 viewer-protocol`, `1/1 manager-protocol`, `23/23 editor-core`, `4/4 editor-gui`, `1/1 editor-host` |
| **Build chọn lọc cả 3 App** | `just build viewer --with-headless`, `just build manager --with-headless`, `just build editor --with-headless` | **PASS** (`16.18 s`, `16.90 s`, `16.61 s` incremental dev) |
| **Kiểm thử đệ qui Phase 3–5 & Ma trận Lưu trữ Vật lý (`verify_phase4`, `verify_phase5`, `bench_phase3_storage`)** | Chạy trực tiếp trên bản `dev` (`target/debug`), 4 ổ đĩa (`tmpfs`, `ssd_ext4`, `hdd_ext4`, `hdd_ntfs`) | **PASS** — Phase 4 (`21` nhóm/`61` đuôi/`48` MIME, `strace` `0` OS font opens, `libheif_loaded_during_png_open=false`, `relink-dev 102.38 ms`, `handoff 5.38 ms`, `AutoFit 1258×918`); Phase 5 (`1080p single_texture`, `6000×4000 tiled_lod`, `20000×3000` panorama, `16384×16384 streamed_overview` RSS `127.6 MiB`, `idle_frames_over_1s=0`); Phase 3 (`strace 0` sibling `stat`, `N=1..10,000` `content_ready` median: `tmpfs 4.07–4.20 ms`, `ssd_ext4 3.95–4.79 ms`, `hdd_ext4 4.00–4.08 ms`, `hdd_ntfs 3.75–4.02 ms`, `abort_during_active_load_exit_ms=67.11`) |
| **Kiểm chứng Đa nền tảng (KDE Wayland / X11 / GNOME sim / Windows CI)** | Live GUI (`WAYLAND_DISPLAY`, `WINIT_UNIX_BACKEND=x11`, `XDG_CURRENT_DESKTOP=GNOME GDK_SCALE=2`) + `.github/workflows/ci.yml` | **PASS (KDE Wayland, X11, GNOME sim)** — X11 screenshots (`verified_x11_{viewer,manager,editor}.png`: `x11 · ppp 1.25 (ui 100% · font 100%)`), GNOME `GDK_SCALE=2` X11/Wayland (`verified_gnome_{x11,wayland}_gdk2_viewer.png`, `0` double scaling); Windows có unit test DPI + `windows-latest` CI cho 9 crates `*-{protocol,core,cli}` (`*-host` chờ `fw_ipc::server` Windows) |
| **Viewer E2E & Benchmarks (`verify_e2e_and_bench.py`)** | `photon-image-viewer[-headless,ctl]` (`target/debug`) | **PASS** — `scenario_b_headless` (`4` replay records, `0` divergences), `scenario_a_c_gui_and_mcp` (`30` UI nodes, `5` MCP responses, OpenGL cyan/red screenshots), `scenario_d_faults` (`9` checks); Headless 10-run median `core_ready 2.287 ms`, `content_ready 3.691 ms`, RSS `21.398 MiB`; GUI 10-run median `gui_frame_ready 71.999 ms`, RSS `79.648 MiB` |
| **Viewer Reader & Containers/Streaming (`verify_phase6_ux_reader_modes.py`, `verify_phase8_containers_and_streaming.py`)** | `photon-image-viewer` + `photon-image-viewerctl` | **PASS** — 4 screenshots Phase 6 + 6 screenshots Phase 8 (`.cbz`/`.pdf`, `12000×12000` QOI `streamed_overview`, `Appearance & Settings`, `Quick Actions`) |
| **Photon Image Manager (`verify_phase7_manager.py`)** | `photon-image-manager[-headless,ctl]` (`target/debug`) | **PASS** — Headless RSS `12.7 MiB`, GUI RSS `87.07 MiB`, `thumb_ram_entries=5`, `thumb_gpu_entries=5`, `disk_cache_files=11` (`.phth`), 6 screenshots `verified_phase7_manager_*.png` |
| **Photon Image Editor (`verify_phase9_editor.py`)** | `photon-image-editor[-headless,ctl]` (`target/debug`) | **PASS** — Cold headless `core_ready 2.56 ms`, `sparse_16k_empty_tiles=0` / `0 B`, `rename_composited_delta=0`, `journal_records_replayed=14` (`0` divergences); GUI `open_4k_ms=55.76`, `idle_gpu_uploads=0`, `pan_zoom_recomposite_delta=0`, `gui_vmhwm_mib=261.99`, 3 screenshots `verified_phase9_editor_*.png` |
| **Phase 10.3 — Command Wrappers, Window Resize/Wake-Up/Restore & UI Standardization (`0.1.7-dev`)** | `just check` + `cargo check --locked` + `python3 scripts/app.py test editor --role full` + live GUI sandbox IPC & screenshots | **PASS** — `18` L3 crates khóa `photon-framework#e898bae` pass `check_deps.py` + `clippy -D warnings` + workspace tests; `debug resize`/`wake-up`/`restore` + chuẩn hóa giao diện Dark/Light (`1920×988` & `1200×775`, Seamless IDE Dock/Menu/Tabs/StatusBar + full-width `Layers`/`History` cho Editor, `CardTransparent` + `bg_app` wrapper/gutter pixel-identical + `Explorer` spring full-height + empty-folder full-height cho Manager, `Card` cho Viewer, `labeled_scrubber` `22pt`, 0 outer sidebar scrollbar) kiểm chứng sống trên KDE Plasma Wayland (`1.25×`) |
| **Phase 10.4 — Viewer AutoFit/Groups/Edit, Companion Apps & Editor Clipboard (`0.1.7-dev`)** | `just check` + `cargo check --locked --workspace --all-targets` + `just build {viewer,manager,editor}` + live GUI sandbox smoke screenshots | **PASS** — `18` L3 crates khóa `photon-framework#8b4546fd` (`comp-egui-kit` 39/39, `comp-egui-viewport` 17/17, `fw-ipc` 2/2); workspace `55` unit tests PASS (`24` `editor-core` gồm `clipboard_copy_layer_copy_merged_and_paste_undo_redo_work`, `11` `viewer-gui` gồm `startup_fit_respects_configured_min_window_for_portrait_and_small_images`, `7` `viewer-core`, `4` `editor-gui`, `3` `manager-gui`, `2` `viewer-protocol`, `1` mỗi `editor-host`/`editor-protocol`/`manager-core`/`manager-protocol`); GUI sống Wayland `1.25×` xác nhận toolbar Viewer (`btn-edit`, `ZoomGroup`, `ActionGroup`, `NavGroup`), menu File/Edit Editor và Settings cả 3 app sạch cảnh báo trùng widget ID |
| **P5 — `editor-gui` idle `shutdown` trên X11 (`0.1.7-dev`)** | `just check` + `just build editor --with-headless` + `verify_phase9_editor.py` + sandbox GUI X11 (`WAYLAND_DISPLAY` unset, `DISPLAY=:0`) gửi `shutdown` khi idle | **PASS** — watcher `host.quit_rx.changed()` gọi `repaint_hook`; process thoát `exit=0` sau `~110 ms` (`shutdown` ctl rc `0`, không rơi về `terminate()`); toàn bộ `verify_phase9_editor.py` PASS |
| **Viewer Plugin Engine + OCR & Translate region (`feat/viewer-plugin-engine`, `0.1.7-dev`, Bản `dev`)** | `just check` + `cargo check --locked --workspace --all-targets` + `scripts/verify_viewer_ocr_translate.py` + `verify_phase5_glow_tiled_lod.py` | **PASS** — `18` L3 crates khóa `photon-framework#2a9a67ab`; `check_deps.py` ALL PASSED (`viewer-{protocol,core,host,headless}` `0%` GUI, `viewer-cli` `0%` GUI/decoder/`fw-runtime`); `clippy -D warnings` + `fmt` clean; tests `viewer-core 22` (anti-aliasing `stale_decode`, boot-KPI `plugin registry == None` + không tạo `<cache>/plugin-snapshots`, journal checksum chỉ từ descriptor, virtual entry không có `file_path`, đổi language huỷ job in-flight), `viewer-gui 28` (semantic node `btn-ocr-tool-*`, click arm/disarm qua 1 command path, draft language không rò trước `Apply`, `RegionSelection` round-trip), `viewer-protocol 11`. Verify script: headless `ocr|translate|ocr_translate|fixture-fail|no-plugin|virtual-CBZ` + GUI lazy discovery → arm tool → run → `done` → cancel → checksum `fnv1a64:*` khớp phép băm descriptor độc lập, không lộ `iVBOR`/pixel trong journal. `verify_phase5_glow_tiled_lod.py` PASS. **`[manual]`**: marquee drag thật trên canvas, progress badge animation, screenshot Dark/Light, DPI `1.25×` overlay alignment, mapping Dual/Vertical — cần WM/GPU thật. **Ghi nhận trung thực**: `verify_e2e_and_bench.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase8_containers_and_streaming.py` fail **y hệt bản `HEAD` sạch** trên VM này (cửa sổ bị WM thu về `529×414` → toolbar auto-hide/overflow, Filmstrip không có texture) nên **không phải hồi quy của nhánh**; `verify_phase4_open_and_formats.py` cần `magick` (không có trên VM) |

---

## 12. Baseline hiện tại (`0.1.7-dev`, `main` @ `9603a72`, monorepo in-repo) — 2026-12-01

| Kiểm chứng | Lệnh | Kết quả |
|---|---|---|
| Workspace tests | `cargo test --workspace` | **PASS** — **283 passed / 0 failed** (31 package, gồm unit + integration) |
| Clippy strict | `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** — 0 warning, 0 error |
| Cổng ranh giới phụ thuộc | `python3 scripts/check_deps.py` | **PASS** |
| Build sạch từ đầu | `cargo clean` (44 131 file / 8.1 GiB) → `python3 scripts/app.py install-dev all --with-headless` | **PASS** — 7 phút 39 giây, exit `0`, 9 wrapper `-dev` + 3 `.Dev.desktop` + icon stage vào `~/.local` |
| Smoke CLI offline | `photon-image-viewerctl --sandbox-dir … formats` / `config path` / `config init` / `config validate` (3 app) | **PASS** — 21 nhóm định dạng, 61 đuôi, 48 MIME |
| `cargo fmt --all -- --check` | **FAIL (nợ có sẵn từ `HEAD`)** — xem ghi chú dưới | **`[known]`** |
| Trạng thái cửa sổ | không chạy (chính sách: agent không tự kiểm GUI) | **`[manual]`** |

**Hai phát hiện khi đối chiếu `HEAD` (`9603a72`) ngày 2026-12-01:**

1. **Clippy strict đang đỏ ở `HEAD`** — `manager-gui` báo `unused import: DesignTokens`
   (`crates/apps/image-manager/gui/src/components/views.rs:13`). `DesignTokens` chỉ được dùng trong
   `#[cfg(test)] mod tests` (dòng 575), nên import cấp module là thừa ở build không-test.
   CI job **Clippy** (`cargo clippy --locked --workspace --all-targets -- -D warnings`) sẽ fail vì lỗi này.
   Đã sửa tối thiểu: bỏ khỏi `use comp_egui_kit::{…}` ở cấp module và thêm `use comp_egui_kit::DesignTokens;`
   trong `mod tests`. Sau sửa: `clippy --workspace --all-targets -- -D warnings` **PASS**, `cargo test -p manager-gui` **4 passed**.
2. **`cargo fmt --check` đỏ ở 13 file** (33 diff hunk) — **toàn bộ là nợ có sẵn**: kiểm chứng bằng
   `git stash` cho thấy số diff **không đổi** khi stash thay đổi của phiên này. Nguyên nhân: repo
   **không có `rustfmt.toml`/`rust-toolchain.toml`** và CI dùng `dtolnay/rust-toolchain@stable` mới nhất,
   trong khi máy local chạy `rustfmt 1.11.0` / `rustc 1.100.0`; một số quy tắc format đã đổi giữa các bản.
   Đây là **T14** trong backlog — thiết lập `rust-toolchain.toml` + format lại toàn repo một lần
   (xem `docs/plans/technical-debt-and-remaining-work.md`). File do phiên này chạm (`views.rs`) đã được
   `rustfmt` sạch.

> Các mục §2–§11 là benchmark lịch sử đo trên máy có WM đủ lớn (KDE Wayland `1.25×`). Trên VM bị WM
> thu nhỏ (`~529×414`), `verify_window_guard.py` (`T12`) thử `debug resize` và chuyển sang `[manual]`
> skip nếu compositor từ chối thay vì fail giả.

---

## 13. Kết quả kiểm chứng sau Đợt T1–T5, T12, T14–T23 (`0.1.7-dev`, `eefe01e`, bản `dev`) — 2026-12-01

| Kiểm chứng | Lệnh | Kết quả |
|---|---|---|
| Cổng đầy đủ workspace (`4/4`) | `just check` (`check_deps.py` + `cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings` + `cargo test --workspace`) | **PASS** — `18` crate L3 đạt 100% ranh giới; `0` warning clippy; `fmt --check` sạch theo `rust-toolchain.toml` (`1.100.0`); **54 suites, 299 passed / 0 failed / 0 ignored** |
| Build 3 app dev + headless (`9` binaries) | `just build viewer --with-headless && just build manager --with-headless && just build editor --with-headless` | **PASS** |
| E2E & Benchmarks (`verify_e2e_and_bench.py`) | `python3 scripts/verify_e2e_and_bench.py` | **PASS** — Scenario A/B/C/D + `16` MCP tools + 10-run headless/GUI (`replay_divergences=0`, `ui_tree_node_count=33`) |
| Formats, `strace` & AutoFit (`verify_phase4_open_and_formats.py`) | `python3 scripts/verify_phase4_open_and_formats.py` | **PASS** — 21 nhóm / 61 đuôi / 48 MIME, `os_font_cache_opens=0`, `libheif_loaded_during_png_open=false`, `autofit=1258×918` |
| Tiled LOD & Huge Streaming (`verify_phase5_glow_tiled_lod.py`) | `python3 scripts/verify_phase5_glow_tiled_lod.py` | **PASS** — `1080p single_texture`, `6000×4000 tiled_lod`, `20000×3000` panorama, `16384×16384 streamed_overview` |
| Reader Modes & Color Panel (`verify_phase6_ux_reader_modes.py`) | `python3 scripts/verify_phase6_ux_reader_modes.py` | **PASS** |
| Manager GUI & Disk Cache (`verify_phase7_manager.py`) | `python3 scripts/verify_phase7_manager.py` | **PASS** |
| Containers `.cbz`/`.pdf`, Options Auto-Close & Quick Actions (`verify_phase8_containers_and_streaming.py`) | `python3 scripts/verify_phase8_containers_and_streaming.py` | **PASS** |
| Editor Core, `.ora` & GUI (`verify_phase9_editor.py`) | `python3 scripts/verify_phase9_editor.py` | **PASS** — `idle_gpu_uploads=0`, `pan_zoom_recomposite_delta=0`, Settings footer `Restore \| OK \| Cancel \| Apply` |
| Viewer OCR & Translate (`verify_viewer_ocr_translate.py`) | `python3 scripts/verify_viewer_ocr_translate.py` | **PASS** — headless + GUI IPC + redesigned `[Region \| Pointer]` & auto-close menu |
| Viewer Quick Edit / Export / Print (`verify_viewer_quick_edit_export.py`) | `python3 scripts/verify_viewer_quick_edit_export.py` | **PASS** — headless PNG/PDF + GUI `btn-qe-*` stack/export/print |

> Mục còn giữ `[manual]`: marquee drag bằng chuột thật trên canvas, queue máy in CUPS vật lý, Save-As hệ thống, và kiểm chứng GNOME Shell thật / Windows native (`T10`/`T11` đang tạm ngưng).

---

## 14. Chuyển hoá OCR & Translate thành Plugin Độc lập Dành riêng Viewer (`0.1.7-dev`, bản `dev`) — 2026-12-03

| Kiểm chứng | Lệnh | Kết quả |
|---|---|---|
| Cổng đầy đủ workspace (`4/4`) | `just check` (`check_deps.py` + `cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings` + `cargo test --workspace`) | **PASS** — `18` crate L3 đạt 100% ranh giới; `0` cảnh báo clippy; `54` suites, **299 passed / 0 failed / 0 ignored** |
| Build 3 app dev + headless | `just build viewer --with-headless && just build manager --with-headless && just build editor --with-headless` | **PASS** (`9` binaries dev) |
| Unit tests plugin độc lập | `python3 -m unittest discover -s plugins/ocr-translate -p "test_*.py" -v` | **PASS** — `6/6` passed (`apps == ["viewer"]`, chuẩn hoá toạ độ `geometry.source`, `mode=ocr`/`translate`, script detect, `cancel`, `missing_image_input`) |
| Viewer Generalized Plugin E2E | `python3 scripts/verify_viewer_ocr_translate.py` | **PASS** — headless (`--plugin` + `--plugin-action` + `--region-rect`, whole-image `viewer.image_action`, `PHOTON_FIXTURE_FAIL`, empty plugin dir, virtual `.cbz`) + GUI IPC (lazy discovery, Workspace menu `ws-plugin-panel:*` auto-close, declarative `plugin-ocr_translate-*`, `plugin run`/`cancel`, `PluginActionJournalEntry` checksum `fnv1a64:9c059b8ec00f1815`) |
| Live GUI screenshot (`plugins/ocr-translate`) | `photon-image-viewer` (`PHOTON_PLUGIN_DIRS=plugins`) + `viewerctl plugin list` + `debug screenshot` | **PASS** — panel `plugin:photon.ocr-translate:ocr_translate` hiển thị đúng `[Region \| Pointer]`, `Mode`, `Source Language` + `swap`, `Target Language`, `[Scan Selection]`, `[Scan Full Page]`, split boxes |
| Viewer E2E & Benchmarks | `python3 scripts/verify_e2e_and_bench.py` | **PASS** — Scenario A/B/C/D, `16` MCP tools (gồm `viewer_plugin_action`), `replay_divergences=0` |
| Reader Modes & Streaming Containers | `python3 scripts/verify_phase6_ux_reader_modes.py` + `python3 scripts/verify_phase8_containers_and_streaming.py` | **PASS** — 4 screenshots Phase 6 + 6 screenshots Phase 8 |

> Chưa chạy trong đợt này (`--no-release`, ngoài phạm vi): `verify_phase4_open_and_formats.py`, `verify_phase5_glow_tiled_lod.py`, `verify_phase7_manager.py`, `verify_phase9_editor.py`, `verify_viewer_quick_edit_export.py`. Mục `[manual]`: marquee drag chuột thật trên canvas, chạy thực tế OCR/translation engine Python bên ngoài (nếu hệ thống chưa cài `rapidocr`/`paddleocr`/`tesseract`/`argostranslate`).

---

## 14. Editor UX Plan (`0.1.8-dev`) — 2026-12-04

| Kiểm chứng | Lệnh / phương thức | Kết quả thực tế |
|---|---|---|
| Cổng workspace + build | `just check` · `just build editor --with-headless` · `python3 scripts/verify_phase9_editor.py` | **PASS** — `check_deps.py`, `fmt --check`, `clippy -D warnings`, `cargo test --workspace`; `idle_gpu_uploads=0`, `pan_zoom_recomposite_delta=0`, `replay_divergences=0` |
| Unit test L2/L3 | `cargo test -p comp-egui-kit -p editor-gui -p editor-core` | **PASS** — `comp-egui-kit 91`, `editor-gui 10` (gồm DnD slot/split semantics, `float_tab_detaches_only_the_requested_tab`), `editor-core 88` |
| Kiểm chứng thị giác tự động | GUI sandbox `photon-image-editor` (`debug ui-tree`, `debug ui-action`, `debug screenshot`) + OCR (`tesseract`) + pixel-diff (PIL) | **PASS** — 6 ảnh `artifacts/visual_editor_01_default.png`, `02/06_properties_{text}.png`, `03_properties_raster.png`, `04_plus_visible.png`, `05_properties_adjustment.png`; OCR xác nhận tab `Properties`, giá trị `64 px`, `640 × 480`, `Brightness / Contrast`; pixel-diff/ASCII xác nhận glyph `+` xuất hiện ở header group khi đóng tab `History` và vắng mặt khi đủ 4 tab |
| `[manual]` | WM thật | Chưa thử kéo-thả tab bằng chuột, hold/right-click/`Shift+U` trên rail, kéo handle `V` → `A` → `Esc` |

---

## 15. Editor Object Select & Multi-object Align (`0.1.9-dev`) — 2026-12-04

| Kiểm chứng | Lệnh / phương thức | Kết quả |
|---|---|---|
| Workspace + build + regression | `just check` · `just build editor --with-headless` · `verify_phase9_editor.py` | **PASS** — `idle_gpu_uploads=0`, `pan_zoom_recomposite_delta=0`, `replay_divergences=0` |
| Unit | core object ops + GUI selection helpers | **PASS** — align/fixed-gap/distribute/transform/batch-delete 1 undo mỗi lệnh; `vector_selection_toggle_all_and_clear`, `union_of_item_bounds_tracks_all_selected_items` |
| Visual E2E | `python3 scripts/verify_editor_object_select.py` | **PASS** — scenario tạo 3 rect, GUI bật Object Select → Select All → Align Top → Deselect; `artifacts/visual_object_select_{01_all,02_aligned,03_deselected}.png`, pixel-diff xác nhận thay đổi, OCR thấy Tool Options |
| `[manual]` | WM thật | Chưa kéo marquee/resize group bằng chuột thật |

## Editor Path Select và sidebar hai hàng (`0.1.9-dev`)

| Phạm vi | Kiểm chứng | Kết quả |
|---|---|---|
| Workspace | `just check` | PASS 4/4, gồm dependency gate, fmt, clippy và tests |
| Editor dev | `just build editor --with-headless` và `python3 scripts/verify_phase9_editor.py` | PASS, gồm E2E headless và GUI OpenGL. Ghi nhận 0 GPU upload khi idle và 0 recomposite do pan/zoom. |
| Undo node | `move_vector_path_nodes_cross_layer_is_one_undo_step` | PASS, gồm nhiều layer, nhiều lần cập nhật cùng gesture và Undo khôi phục shape |
| Tab drag-and-drop | `tab_drag_reports_insert_and_split_drop_zones`, `dropping_single_tab_in_its_own_row_preserves_the_group` | PASS qua sự kiện egui |
| GUI sandbox | `ui-tree`, Select All Nodes, Deselect Nodes, screenshot Dark/Light | PASS, xác nhận hai hàng và chọn node trên hai Vector Layer |
| Thao tác chuột thật | Kéo node và chuyển tab giữa hai hàng | `[manual]` Chưa kiểm chứng |
