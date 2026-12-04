# Photon Image Suite — Walkthrough Archive

Lưu trữ chi tiết các giai đoạn trước của dự án.

## Phase 1 — Deep Framework (`L1`), Cô lập Headless/CLI & Verification Viewer (`0.1-dev`)

- **Mục tiêu**: Thiết lập 1 Git repository / 1 Cargo workspace duy nhất theo PLAN v6, bóc tách và nâng cấp tầng hạ tầng sâu `fw-*` từ `tienv2i/photon`, trích 2 component tối giản (`comp-image`, `comp-egui-viewport`) và kiểm chứng toàn trình qua ứng dụng `image-viewer` đơn giản.
- **Kết quả chính**:
  - Hoàn thiện 8 crate L1 (`fw-protocol`, `fw-storage`, `fw-runtime`, `fw-observe`, `fw-ipc`, `fw-cli`, `fw-shell`, `fw-automation`) hoàn toàn không phụ thuộc GUI hay image decoder; bổ sung cô lập `(app_id, profile, instance_id)`, bộ nhớ đệm `idempotency_key`, giới hạn khung NDJSON `1 MiB`, kiểm tra UID `SO_PEERCRED` và router debug có deadline.
  - Tách riêng `viewer-headless` (`3.84 MiB`, chạy sạch khi gỡ `DISPLAY`/`WAYLAND_DISPLAY`), `viewer-cli` (`2.15 MiB`, 0 GUI/decoder/actor, tích hợp MCP `2024-11-05` `stdio`) và `viewer-gui` (`11.58 MiB` trên `eframe 0.37` `glow`).
  - Vượt qua toàn bộ kịch bản kiểm chứng A–G (screenshot OpenGL thật trên Wayland 125% fractional scale, click nút GUI thật qua `raw_input_hook`, replay `divergences = 0`, 9 bài kiểm thử lỗi và cô lập 2 `AppCore` trùng tên instance).

## Phase 2 — Shared GUI Kit (`comp-egui-kit`) & App-Local Viewer Components

- **Mục tiêu**: Xây dựng bộ Shared GUI Components mỏng dựa trên `egui 0.37` hỗ trợ đồng nhất **GNOME (Wayland/X11), KDE Plasma và Windows** (đặc biệt xử lý triệt để lỗi double scaling), đồng thời tổ chức lại các thành phần đặc thù của Image Viewer thành App-local components mà không phá vỡ khả năng headless, CLI, IPC, MCP hay automation.
- **Kết quả chính**:
  - **L2 `crates/components/comp-egui-kit`**:
    - `dpi`: Triển khai `PlatformDpiProbe`, `resolve_scale_state` và `DpiController` tách biệt `native_pixels_per_point`, `user_ui_scale` (`set_zoom_factor`) và `effective_font_scale`; chặn hoàn toàn double scaling từ `GDK_SCALE` / `Xft.dpi` trên GNOME Wayland và GNOME X11.
    - `fonts`: Tích hợp `egui_system_font_provider` + `fontique` (`fontconfig-dlopen` trên Linux, `DirectWrite` trên Windows) nạp font bằng `mmap`, tự động chọn họ chữ bản địa (`Adwaita Sans`/`Cantarell`, `Noto Sans`, `Segoe UI`) kèm fallback đa ngôn ngữ (Tiếng Việt, CJK).
    - `theme` & `icons`: Chuyển bảng màu trung tính Studio (`Dark`/`Light`/`System` qua `ThemePreference`) và `DesignTokens` sang `egui`; bổ sung `icons` vẽ vector trực tiếp trên `Painter`, khắc phục triệt để lỗi ô vuông `▯` của ký tự Unicode trên nút điều hướng ở Phase 1.
    - `dialogs` & `widgets`: Bổ sung `PendingDialog` gọi `rfd` bất đồng bộ ngoài luồng GUI (XDG Desktop Portal trên GNOME/KDE, Win32 `IFileDialog` trên Windows) và bộ shared widgets trả về `egui::Response` gốc.
  - **L3 App-local Components (`crates/apps/image-viewer/gui/src/components/*`)**:
    - Tách gọn `top_bar.rs`, `canvas_stage.rs`, `inspector_panel.rs` (hiển thị metadata ảnh + chẩn đoán DPI/Font thời gian thực), `appearance_popover.rs` (đổi trực tiếp Theme, UI Scale, Font Scale, Display Font) và `status_bar.rs`.

## Phase 3 — Fast Image Loading, Adaptive I/O, Virtualized Filmstrip & Per-App Build/Install/Config

- **Mục tiêu**: Tách hoàn toàn đường găng hiển thị ảnh đầu tiên khỏi việc quét thư mục lớn, điều tiết I/O thích ứng theo từng ổ đĩa (`SSD` vs `HDD` vs `NTFS/FUSE`), xây dựng pipeline thumbnail có trần RAM/GPU cùng thanh Filmstrip ảo hóa `O(visible)` ở tầng App-local, đồng thời chuẩn hóa hệ thống `build`, `install`, `install-dev` và `config.json` độc lập cho từng ứng dụng.
- **Kết quả chính**:
  - **L2 `comp-image` & `comp-dir-scan`**:
    - Bổ sung đọc nhanh header **EXIF Orientation (`1..=8`)** cho cả JPEG (`APP1`) và PNG (`eXIf`) cùng bộ tạo thumbnail giữ nguyên tỷ lệ khung hình theo bậc kích thước chuẩn **`128 / 192 / 256 / 384 px`**.
    - Tạo `comp-dir-scan` thuần dữ liệu: quét thư mục `name-first` theo lô (`batch_size = 256`) có cờ hủy hợp tác `AtomicBool` (chứng minh bằng `strace`: **0 lời gọi `stat` lên 999 tệp anh em** trong thư mục 1.000 tệp), sắp xếp tự nhiên bảo toàn `PathBuf` gốc không mất mát dữ liệu và tự nhận diện `tmpfs`, `LocalSsd (ROTA=0)`, `RotationalHdd (ROTA=1)`, `SlowMountOrFuse`, `NetworkOrRemote`.
  - **L3 `ViewerCore` Zero-Wait & `VolumeIoGate` (`viewer-core`)**:
    - Mở 1 ảnh đơn giải mã và xuất `content_ready` ngay (`~3.4–3.9 ms` ngay cả trong thư mục `10.000` tệp trên HDD cơ học `ext4`/`ntfs`), sau đó hợp nhất danh sách quét nền theo `ItemId` ổn định mà không giải mã lại ảnh hay reset zoom/pan.
    - `VolumeIoGate` giữ 1 slot riêng cho Foreground, cache thông tin thiết bị theo thư mục cha và tự động chặn/hoãn tác vụ nền trên ổ `Conservative` khi ảnh chính đang đọc (`deferred_bg_admissions` được ghi nhận đầy đủ qua `query io-diagnostics`).
  - **L3 App-Local Virtualized Filmstrip (`viewer-gui`)**:
    - Triển khai `filmstrip.rs` trên `ScrollArea::horizontal().show_viewport` (mặc định OFF `0 B` chi phí; khi ON với `10.000` ảnh chỉ tạo đúng `26` UI semantic nodes), `thumbnail_coordinator.rs` (hàng đợi `<= 64`, RAM LRU `32 MiB`, Negative Error Cache `15s` TTL) và `thumbnail_textures.rs` (GPU LRU `32 MiB`, `<= 3` uploads/frame, thu hồi ngay 100% VRAM thumbnail khi tắt strip). Khắc phục luôn độ tương phản chữ của nút `Secondary` trên nền sáng (`Color32::PLACEHOLDER`).
  - **Per-App Build / Install / `install-dev` & Independent Config (`justfile`, `scripts/app.py`, `ViewerConfig`)**:
    - Tách bạch `config.json` bền vững của từng app (`~/.config/photon-image-viewer[-dev]/config.json`, quản lý offline qua `photon-image-viewerctl config {path,show,init,validate}`) khỏi `ui_state.json` của từng cửa sổ.
    - Hỗ trợ `just build viewer`, `just build-headless viewer`, `just install-user viewer` và `just install-dev viewer` (tạo bộ `-dev` + `.Dev.desktop` chạy song song cô lập 100% với bản Prod và không đụng tới bộ `photon` cũ trên máy).

## Phase 4 — Single Built-in `Noto Sans`, Shared `comp-open`, Multi-Format Codecs, Full MIME, `AutoFit`, `MultiWindow` & Modal Lock (`0.1.1-dev`)

- **Mục tiêu**: Tối ưu khởi động bằng 1 font `Noto Sans` nhúng duy nhất (`0` đọc OS font cache), tạo component dùng chung `comp-open`, mở rộng định dạng ảnh hiện đại (gồm lazy `dlopen` `libheif.so.1` cho `HEIC/HEIF`), đăng ký đầy đủ `44` MIME ảnh khi cài đặt + tối ưu `install-dev` siêu nhanh, đồng thời tinh chỉnh `AutoFit` kích thước cửa sổ lúc mở, đa cửa sổ `MultiWindow`, khóa UI khi mở modal hệ thống và thiết lập hệ thống Agent phân cấp.
- **Kết quả chính**:
  - **L2 `comp-egui-kit` (Font `0`-Cache, Drag-Drop & Modal UI Lock)**:
    - Tắt `default_fonts` của `egui`/`eframe` và chuyển `system-fonts` thành feature tùy chọn; nhúng duy nhất `NotoSans-Regular.ttf` (`607.9 KiB` `SIL OFL-1.1`), giữ `FontSourcePolicy` (`BuiltinNotoOnly`, `CustomFontFiles`, `SystemCatalog`) sẵn sàng. Chứng minh bằng `strace`: **`0` lời gọi đọc font hệ thống**, giảm Peak RSS xuống **`76.71 MiB`**.
    - Bổ sung `drop_target` (`poll_file_drop`, `paint_drop_overlay`) và `paint_modal_lock_scrim` phủ `Order::Foreground` nuốt toàn bộ thao tác chuột/cuộn khi modal hệ thống (`Open File` / `Open Folder`) đang mở.
  - **L2 `comp-open` & `comp-image` + L1 `fw-storage` `recent.json`**:
    - Tạo crate L2 `comp-open` (`0%` GUI/decoder): đăng ký `21` nhóm định dạng (`61` đuôi, `44` MIME XDG — tạm hoãn `cbz/zip/pdf`), magic-byte sniffer (gồm `ftyp` `heic`/`heif`/`avif`), giải mã `file://` URI, mở rộng thư mục và bộ lọc hộp thoại.
    - Mở rộng `comp-image` hỗ trợ `PNG/APNG`, `JPEG`, `WebP`, `GIF`, `BMP`, `TIFF`, `QOI`, `TGA`, `ICO/CUR/ICNS`, `PNM`, `HDR`, `EXR`, `Farbfeld`, `DDS`, `AVIF`, `JXL`, `SVG/SVGZ`, `PSD`, Camera `RAW` và lazy `dlopen("libheif.so.1")` cho `HEIC/HEIF/HIF` (`libheif_loaded_during_png_open = false`).
  - **L3 `AutoFit`, `MultiWindow`, Full MIME `install-dev` & Hierarchical Agents**:
    - Bổ sung `WindowConfig` (`WindowInstanceMode::{MultiWindow, SingleWindowReuse}` + pooled slots `default` / `win-2`... + `--reuse-window`, `StartupWindowFitMode::{AutoFit, RememberLastSize, FixedSize}`) trong `ViewerConfig`; `compute_startup_window_fit` tự thu cửa sổ ảnh `4800×3200` về `1258×918 px`.
    - Đưa `44` MIME ảnh vào `.desktop.in` + `scripts/app.py`, tối ưu `install-dev` (`~2.0s` incremental, `relink-dev 94.29 ms`).
    - Thiết lập quy tắc Agent phân cấp (`AGENTS.md` tầng L1/L2/`image-viewer`, `.agents/skills/*`) và script `scripts/bump_version.py` (`0.1.0-dev -> 0.1.1-dev`).

## Phase 5 — `Glow` Tiled + Multi-Resolution LOD, Streaming PNG Guard, `dialogs::{system, custom}`, Wayland `AutoFit` & Dev-First Verification (`0.1.2-dev`)

- **Mục tiêu**: Nâng cấp động cơ render ảnh trên `egui + eframe + Glow` để xử lý mượt từ ảnh thường đến ảnh khổng lồ vượt `GL_MAX_TEXTURE_SIZE` và vượt trần RAM, tách `dialogs::{system, custom}` cho UI Kit, khắc phục triệt để căn chiều ngang `AutoFit` lúc khởi động trên Wayland, và chuẩn hóa quy trình kiểm chứng mặc định bằng bản `dev` (`--release` chỉ chạy khi được yêu cầu).
- **Kết quả chính**:
  - **L2 `comp-egui-kit` (`dialogs::{system, custom}`, `Icon` & `edge_nav_button`)**: Tách `dialogs.rs` thành `dialogs/system.rs` (`PendingDialog`, `FileFilterSpec`) và `dialogs/custom.rs` (`modal_dialog`, `confirm_dialog`, `popover_window`, `settings_dialog` kèm scrim khóa UI, tabs & footer chuẩn); bổ sung `Icon::ImageFile`, `Icon::Settings` và widget `edge_nav_button` (`56 pt` vùng viền trái/phải canvas: luôn hiện khi có lề, tự ẩn khi ảnh tràn mép và hiện lại khi hover).
  - **L3 UI Toolbar Icon, Edge Navigation & Settings Modal (`viewer-gui`)**: Chuyển toàn bộ nút trên `top_bar.rs` sang icon + tooltip (`min_width_pt = 560 pt`, status bar cắt chữ tránh tràn khi cửa sổ hẹp), gắn 2 nút Back/Next cạnh canvas (`canvas_stage.rs` + `compute_edge_nav_overlap`), thay popover rời bằng `settings_dialog.rs` 3 tab (`Appearance`, `Window & Startup`, `I/O & Cache`).
  - **L2 `comp-image::tiled` + `DecodeBudget`**: Tách biệt `DecodeLimits` (an toàn tới `32,768 px` / `300 MP`) khỏi `DecodeBudget` (`ram_budget_mib = 512`, `single_tex_max_edge = min(GL_MAX_TEXTURE_SIZE, 4096)`, `64 MiB`). Sinh Base Overview (`<= 2048 px`) + `MipPyramid` + hàm cắt tile `512×512` (`510×510` nội dung + `1 px` viền clamp), cùng `stream_png_overview` (`png::Decoder::next_row` tốn `O(width)` RAM cho PNG khổng lồ như `16,384×16,384` `1.07 GiB` raw).
  - **L2 `comp-egui-viewport::tiled` (`TiledViewportPool`)**: Kích hoạt hardware mipmap (`OVERVIEW_TEXTURE_OPTIONS`) cho ảnh thường và Base Overview; vẽ tile `512×512` với UV `[1/512 .. (1 + content)/512]` không vết nối, ưu tiên tâm màn hình + vành prefetch `1` tile (tối đa `4` uploads/frame), thu hồi và tái sử dụng slot GPU qua `TextureHandle::set_partial` (`glTexSubImage2D`).
- **L3 `AutoFit` Wayland Fix & Telemetry (`viewer-protocol`, `viewer-core`, `viewer-gui`, `viewer-cli`)**: Chờ Frame 0 hoàn tất map cửa sổ (`frame_id >= 1`, kiểm tra hội tụ `content_rect` tối đa 4 nhịp và nâng `min_width_pt` lên `760 pt`) khắc phục việc KWin Wayland ghi đè `InnerSize` khiến ảnh mọi tỷ lệ mở ra khớp chuẩn chiều ngang lẫn chiều dọc (`1920×1080 -> 1499×918 px`, `2400×600 -> 1633×550 px`, `20000×3000 -> 1633×550 px`); bổ sung `ViewerQuery::ViewportDiagnostics` và mục `Glow Viewport & LOD` trong Inspector.
  - **Quy ước Dev-First Verification (`0.1.2-dev`)**: Cập nhật `AGENTS.md`, `justfile` và toàn bộ 4 script `verify_*.py` / `bench_phase3_storage.py` sang mặc định kiểm chứng trên `target/debug` (`--release` là tuỳ chọn khi yêu cầu).

## Phase 6 — UI/UX Polish, Reorderable Sidebar, Color Scrubbers, Smart Dialogs & Manga Dual / Manhwa Vertical Modes (`0.1.3-dev`)

- **Mục tiêu**: Nâng cấp trọn vẹn trải nghiệm tương tác của Image Viewer đồng thời mở rộng bộ L2 shared components (`comp-egui-kit`, `comp-egui-viewport`, `comp-image`) và tài liệu chuẩn ([`docs/COMPONENTS.md`](../COMPONENTS.md)) cho các ứng dụng kế tiếp (`image-browser`, `image-editor`).
- **Kết quả chính**:
  - **Cửa sổ, Focus & Smooth Resize (`viewer-host`, `viewer-core`, `viewer-gui`, `comp-image`)**: Thêm `probe_oriented_dimensions` & lưu kích thước màn hình cuối vào `ui_state.json` để mở cửa sổ vừa khít ngay Frame 0; hỗ trợ `ViewerCommand::ActivateWindow` truyền `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID` qua `xdg_activation_v1` (kèm `winit`/`RequestUserAttention` fallback) để restore + focus cửa sổ khi `--reuse-window` / `focus`; tạm thời tắt chặn trùng ảnh ở chế độ `MultiWindow` (`PREVENT_DUPLICATE_IMAGE_WINDOWS = false`) để mở tự do nhiều cửa sổ cùng 1 ảnh; thêm `[profile.dev] opt-level = 1`, `.constrain(false).movable(false)` cho edge nav và trì hoãn upload tile khi đang resize.
  - **Auto-Hide Bars, Toolbar thông minh, Nút Refresh & Menu chuột phải (`top_bar.rs`, `status_bar.rs`, `comp-egui-kit`)**: Sửa dò va chạm toolbar trong Manhwa strip (chỉ auto-hide khi nội dung cuộn chạm vùng top, giữ thanh toolbar hiện khi ở đầu trang), dùng `hover_pos()` để thoát cửa sổ không kẹt hover; giữ duy nhất nút `Open` (icon `FolderOpen`) ở trái, đưa `Refresh (F5)` vào cụm giữa ngay trước `Zoom` và đưa `Filmstrip` ra sau cụm chế độ xem ngay trước `Color & Light`; giữ cứng `Back`/`Fullscreen`/`Next` và menu chuột phải có `Open With...`, `ClipboardService`, Trash/Delete.
  - **Unified Borderless Right Sidebar (Ghim, Splitter & Session-Only) (`comp-egui-kit::{sidebar,widgets}`)**: Gỡ viền/nền của `sidebar_container` (`clear_color = bg_canvas`), tự động dịch các panel sidebar lên sát đỉnh (`44 pt -> 8 pt`) khi top toolbar ẩn; bổ sung nút ghim (`Icon::Pin` trong `SidebarDockState`), thanh kéo `sidebar_splitter` chỉ xuất hiện giữa 2 panel kề nhau (phía dưới trượt lên che/cắt gọn phía trên), `truncated_label` & thu gọn chữ `...` trong `key_value_row`, đồng thời không lưu trạng thái mở panel/filmstrip qua các lần khởi động lại.
  - **Dual View (Manga RTL/LTR) & Vertical Strip View (Manhwa)**: Bổ sung `ViewerViewMode::{Single, Dual, Vertical}`, `ViewerCommand::{SetViewMode, SetReaderOptions, SyncActiveIndex}`, `SharedReaderHub` (dò kích thước header nền + decode trang theo vùng nhìn giới hạn LRU trên `VolumeIoGate`), tính hình học Spread/Strip trong `comp-egui-viewport::reader` và điều khiển đầy đủ qua toolbar/phím tắt (`S`/`D`/`M`), popover Reader Options và `viewer-cli`.

## Phase 7 — Photon Image Browser, Shared L2 Expansion, Sidebar Header Polish & Viewer Viewport Background (`0.1.4-dev`)

- **Mục tiêu**: Xây dựng ứng dụng **`photon-image-browser`** (độc lập build/install/config, chưa gồm Batch & Plugins) ưu tiên mở rộng bộ **L2 Shared Components (`comp-*`)**, chuẩn hóa bố cục Browser theo Menu Bar + Quick Actions và vùng Address/Controls/Grid dùng chung một nền `bg_canvas`, đồng thời bỏ icon phía trước tiêu đề mọi panel Sidebar và thêm tuỳ chọn màu nền Viewport trong Settings của Image Viewer.
- **Kết quả chính**:
  - **Mở rộng L2 Shared Components (`0%` duplicate logic, vượt qua 100% `check_deps.py`)**:
    - `comp-dir-scan`: Bổ sung `browser.rs` (entry formatting, natural sort, substring/regex filter, visible linear/grid range math, subfolder tree listing) và `fs_ops.rs` (copy/move/rename/new folder/duplicate/trash `gio`/FreeDesktop Trash 1.0/delete).
    - `comp-image::thumb_cache`: Bộ nhớ đệm ổ đĩa bền vững định dạng QOI (`PHT1` `.phth`, atomic writes, kiểm tra `(file_bytes, modified_ms, bucket_px)`, cắt trần dung lượng).
    - `comp-egui-viewport::thumb_pool`: Bộ `ThumbnailTexturePool` GPU LRU có ngân sách bytes và giới hạn `<= 4` uploads/frame dùng chung cho Browser/Filmstrip/Editor.
    - `comp-egui-kit`: Bổ sung **`menubar_row`**, **`segmented_control` / `segmented_control_sized`** (`[op1 | op2 | op3]` liền khối có viền + separator dọc theo UI Design Rules), **`toggle_switch`**, **`preset_color_dropdown`** & **`color_picker_dialog`** (HSV Color Wheel + Value bar + `#RRGGBB` + XDG Portal **`Pick`** + **`Checkerboard`** batched `Mesh`), **`dual_list_organizer`** (Office 2-pane Quick Actions customizer), **`floating_panel`** & **`SidebarDockState` floating geometry/restore** (`allow_floating` tuỳ chọn ở code, ẩn `↑`/`↓` khi floating), **`popup_menu_with_rects`** (`PopupMenuOutcome` hỗ trợ `PopupMenuEntry::Segmented`), **`setting_row` / `setting_toggle_row` / `setting_dimensions_row`** (Grid 2 cột khoá chặt cột nhãn & mép phải chung), `breadcrumbs_bar`, `filter_search_bar`, `thumbnail_card`, `list_row`, **`details_table_header` / `details_table_row`**, `sidebar_container_side`, bỏ icon/Pin trên header `sidebar_panel`, **`OpenFile` vs `FolderOpen` vector/SVG icons**, **`AntiAliasingMode`**, sửa `popup_menu` ngắn không kẹt `ScrollArea` 2 dòng, modal **backdrop ở `Order::Middle`** (`move_to_top`) dưới Dialog `Order::Foreground`, chỉ cho resize góc dưới bên phải, và bỏ animate co giãn khi chuyển tab.
  - **Ứng dụng `photon-image-browser` (`6` crates: `browser-{protocol,core,host,headless,cli,gui}` + Packaging)**:
    - Menu Bar + Quick Actions (`Open Folder` ở đầu, tuỳ chỉnh vị trí & bật/tắt từng nút qua Office `dual_list_organizer` trong Settings Tab `Quick Actions`, progressive `...`, nút phải mở menu **`Appearance & Settings`** gồm segmented `[Dark | Light | System]` + bật/tắt 4 panels + Reset Layout + `Settings…`), vùng Address Bar co gọn 1 dòng bằng `...` (`btn-header-overflow`) + View Controls `[Grid | List | Details]` segmented và khung nội dung `O(visible)` nằm gọn chung trong **một card panel `bg_surface` nổi** đồng bộ với các dock xung quanh.
    - Hai dock Left (`Quick Access` đồng bộ `favorites_hook` lưu bền vững vào `config.json` không bị GUI snapshot ghi đè, `Explorer` với nút micro **`/`** ngay trên titlebar duyệt cây toàn hệ thống chỉ hiển thị thư mục & tự bung nhánh tới thư mục hiện tại) & Right (`Preview`, `Info & Inspector`), toàn bộ panels hỗ trợ toggle **Float / Dock**.
    - Settings 4 tab dạng Grid 2 cột hỗ trợ chỉnh **Min Window Size (`W × H`)**, **lưu & khôi phục trạng thái giao diện (`ui_state.json`)** cùng chính sách **`StartupFolderMode`** (`Reopen Last Folder` / `Open Custom Folder` kèm `Browse…` / `Default`).
    - Đầy đủ Headless (`photon-image-browser-headless`), CLI + MCP `2024-11-05` (`photon-image-browserctl`), journal replay (`0` divergences), `install-dev` (`photon-image-browser-dev` + `.Dev.desktop` & icon SVG), và mở ảnh trực tiếp sang `photon-image-viewer`.
  - **Nâng cấp UI/Graphics, Floating Panels, Toolbar Layout & Settings cho Viewer (`viewer-{protocol,gui}`)**:
    - Tổ chức lại Settings 4 tab dạng Grid 2 cột căn thẳng tuyệt đối một mép phải (`Appearance`, `Window & Startup`, `Quick Actions`, `I/O & Cache`): đơn dropdown **`ViewportBackground`** hỗ trợ **`Checkerboard`** (batched `Mesh`) và **`Custom #RRGGBB`** (`color_picker_dialog` HSV + `Pick`), tuỳ chỉnh **Quick Actions** kiểu Office kèm canh lề **`Float Left | Center | Right`** + **`Pinned Left Open`** + **`OpenFile` / `OpenFolder`**, **Min Window Size (`W × H`)**, **Overlay Filmstrip**, **Use SVG Icons**, **Anti-Aliasing**, **Hardware Acceleration (Glow GPU)** & **`remember_ui_state`**.
    - Hai bảng **`Image Inspector`** & **`Color & Light`** mặc định mở dưới dạng **Floating Panel** (kéo tiêu đề di chuyển, resize góc dưới phải, ẩn nút `↑`/`↓`, bấm nút Dock ở header để gắn lại vào sidebar & lưu vị trí vào `ui_state.json`), menu **`Appearance & Settings`** và nút **`Back to Photon Browser` (`Icon::ArrowLeft`)** cuối cụm giữa.

## Phase 8 — Containers (`.cbz`/`.zip`/`.pdf`), Non-PNG Large-Image Streaming, Popover & Floating Polish & Ungrouped Priority Quick Actions (`0.1.5-dev`)

- **Mục tiêu**: Mở rộng **Image Viewer** hỗ trợ đọc trực tiếp archive **`.cbz`/`.zip`** và tài liệu **`.pdf`** trên cả Filmstrip, Dual Spread, Manhwa Strip & Color & Light; mở rộng **Tier-3 streaming** ngoài PNG; khắc phục giới hạn kéo dãn Floating Panel, sửa triệt để cơ chế toggle menu/popover (`Appearance & Settings` kèm UI Rule #7 trong `AGENTS.md`); và tách lẻ toàn bộ các nút trong **Quick Actions** bỏ khóa cứng topbar kèm nút ưu tiên giữ hiển thị.
- **Kết quả chính**:
  - **Container `.cbz` / `.zip` / `.pdf` & Virtual Locators (`comp-open`, `comp-image`, `viewer-core`, `viewer-gui`)**:
    - Bổ sung `comp-open::virtual_path::VirtualEntryRef` (`photon-zip://`, `photon-pdf://` lossless percent-encoded, bảo toàn `PathBuf` thật qua `.container_path()`) cùng bảng format/MIME mở rộng (`cbz`, `zip`, `pdf`, `48` MIME).
    - Tạo `comp-image::container` liệt kê tự nhiên entry `.cbz`/`.zip` (`zip` deflate/store, bỏ `__MACOSX`) và thăm dò/raster từng trang `.pdf` không tệp tạm qua Poppler (`pdfinfo` + `pdftoppm` stdout P6 PPM).
    - Nối vào `viewer-core` (`Open`/`OpenFiles`/`VolumeIoGate::resolve_volume`), `status_bar.rs`, `inspector_panel.rs`, `filmstrip.rs` và `main.rs` (chặn xóa/chuyển trang đơn bên trong archive/PDF, dùng `.container_path()` cho `BackToBrowser`/`OpenWith`/OS Picker), đồng thời sửa lỗi kích thước texture `reader_tex_cache` cho `TiledLod` (`canvas_stage.rs`), copy ảnh full-res `pyramid[0]` và lỗi trừ lặp `strip_reserve` ở chế độ Overlay Filmstrip.
  - **Streaming Ảnh Lớn Ngoài PNG (`comp-image::{tiled, lazy_ffi, extended, thumbnail}`)**:
    - Bổ sung `OverviewAccumulator` đa kênh (`1..=4` channels) hỗ trợ stream `O(width)` / scale-on-decode cho **TIFF** (striped/tiled 8/16-bit RGB/RGBA/Gray/GrayA/CMYK), **JPEG** (lazy `dlopen("libturbojpeg.so.0")` `tjDecompressToYUV` / `tjDecompress2` với scale factor `TJSCALED` tối ưu RAM), **QOI** (`qoif` streaming), **BMP** (`BI_RGB` + `BI_BITFIELDS`), **TGA** (`type 2` + RLE `type 10`), **PNM** (`P5`/`P6`), **Farbfeld**, **SVG/SVGZ** (`resvg` scale trực tiếp), và **PNG 16-bit** (`output_color_type()`).
  - **Floating Panel Multi-Side Resize & Popover `Appearance & Settings` (`comp-egui-kit`, `viewer-gui`, `browser-gui`, `AGENTS.md`)**:
    - Cho phép kéo dãn Floating Panel ở mọi cạnh/góc (trái/phải/dưới/góc dưới-trái/góc dưới-phải, bỏ khóa nửa giao diện và không co chiều cao theo nội dung ngắn).
    - Bổ sung `PopupMenuOptions { trigger_rect, trailing_check, stay_open_ids }` & `popup_menu_with_options`: ấn lần 1 mở, ấn lần 2 đóng (tránh double-flip click-outside), các tuỳ chọn toggle (`Image Inspector`, `Color & Light`, `Thumbnail Filmstrip`, `Dark/Light/System`, panel của Browser, `Reader Options`) giữ nguyên popover với dấu kiểm **`Icon::Check`** ở cuối bên phải (`trailing_check: true`), chỉ đóng khi bấm lệnh hành động (`Reset Panel Layout`, `Settings…`); ghi nhận thành **Nguyên tắc UI #7** trong `AGENTS.md`.
  - **Quick Actions Tách Lẻ, Tự Ẩn & Ưu Tiên Giữ Hiển Thị (`comp-egui-kit`, `viewer-protocol`, `viewer-gui`)**:
    - Tách `ViewerQuickActionId` thành **24 mục đơn lẻ** (gồm `Prev`, `Fullscreen`, `Next`, `BackToBrowser`, `ZoomIn/Out/ActualSize/FitWindow`, `FlipH/V`, `RotateLeft/Right/ResetRotate`, `ViewSingle/Dual/Manhwa/ReaderOptions`, v.v.) cùng ánh xạ di trú ngược tự động cho JSON `config.json` cũ (`zoom`, `flip`, `rotate`, `view_modes`).
    - Bổ sung `dual_list_organizer_with_priority` gắn nút **`Icon::Pin`/`PinOff`** cạnh từng nút đang bật trong danh sách bên phải; bỏ hoàn toàn cơ chế khóa cứng nhóm `Prev/Fullscreen/Next` ở `top_bar.rs` và để cơ chế thu gọn tự động `...` ưu tiên ẩn các nút chưa ghim trước khi tới các nút được ghim ưu tiên.

## Phase 9 — Photon Image Editor (`9A–9E`: Sparse Tiled Engine, Persistence, Benchmarks & Backlog Fixes) (`0.1.6-dev`)

- **Mục tiêu**: Xây dựng ứng dụng **`photon-image-editor`** (`editor-{protocol,core,host,headless,cli,gui}`) qua các chặng **9A–9E** theo kiến trúc 3 tầng của Photon Framework (sparse CoW `256×256` tiles, W3C compositing, GPU `512×512` tiled canvas, OpenRaster `.ora` & `.psd` stack persistence, atomic safe save/export, automation/replay, golden & E2E benchmarks), đồng thời khắc phục 2 lỗi UX trong `docs/plans/post-phase-9-backlog.md` (#1 Scroll Zoom độc lập FPS dùng chung & #2 tách vùng Edge Nav khỏi Overlay Filmstrip ở Viewer) và chuyển đổi giấy phép workspace sang **Apache License 2.0 + `NOTICE`**.
- **Kết quả chính**:
  - **9A–9D Core, Compositor & Workspace UI (`editor-{protocol,core,host,headless,cli,gui}`)**:
    - Triển khai `TiledSurface` / `TiledMask` `256×256` sparse Copy-on-Write (`0` tiles / `0 B` cho layer rỗng `16384×16384`, `DuplicateLayer` clone `Arc` `0` byte pixel), 7 chế độ hòa trộn W3C Straight-RGBA8, mask liên kết/ngắt liên kết, clipping chains, `TilePixelDelta` + `gesture_id` Undo/Redo, và `48×48` lazy layer thumbnails.
    - Nối `CompositorWorker` + `CpuCompositeCache` ngoài luồng UI vào `comp-egui-viewport::TiledViewportPool` (`512×512` `510+1px` guard border, `Linear` `< 4.0×` / `Nearest` `>= 4.0×`, `0` alpha double-compositing, hủy ngay tác vụ lỗi thời `cancelled_jobs`, `0` idle GPU uploads).
  - **9E Persistence, GUI UX, CLI & Automation (`comp-image`, `comp-open`, `editor-{core,gui,cli}`)**:
    - Bổ sung `decode_psd_stack` (bọc `catch_unwind` per layer) và `encode_image_rgba8` (PNG, JPEG trên nền trắng, WebP, TIFF, BMP, TGA, QOI, ICO, GIF) tại `comp-image`; đăng ký `OPENRASTER_FORMAT_SPEC` + magic check tại `comp-open` (bảo toàn bất biến `21` nhóm/`61` đuôi của Viewer).
    - Hoàn thiện `editor-core::io`: đọc/ghi `.ora` round-trip (`mimetype` Stored đầu tiên, `stack.xml` lồng `<stack>`, `data/layer_*.png` crop thưa + `1×1` layer trống, `mergedimage.png` stream theo dải, `Thumbnails/thumbnail.png`, metadata `photon:*` bảo toàn mask/clipping), `SaveDocument` / `ExportDocument` nguyên tử `.tmp` + `.bak` (`fw-storage`), từ chối silent flatten (`flatten_confirmation_required`) và chặn ghi đè file nguồn (`cannot_overwrite_source` chống traversal/symlink).
    - Nối `Save` / `Save As` / `Export` native dialogs + modal xác nhận flatten, phím tắt (`Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+Shift+E`, `Ctrl+Z`, `Ctrl+Shift+Z`/`Ctrl+Y`, `Ctrl+J`), `NewDocument` tới `16384`, hiển thị `state.last_error`, căn DPI `1:1` vật lý, thực thi `PerformAction` + pan/zoom/idle-upload telemetry và bổ sung đầy đủ subcommands + `journal export/replay` cho `photon-image-editorctl`.
  - **Sửa 2 lỗi Backlog (`comp-egui-viewport`, `image-viewer`, `image-editor`) & Kiểm chứng toàn diện**:
    - Chuẩn hóa `raw_wheel_scroll_y` + `compute_scroll_zoom_factor` dùng logarit độc lập FPS ở `comp-egui-viewport` (dùng chung cho Viewer & Editor) và kẹp `edge_nav_max_bottom_y` trên Viewer để nút Back/Next không bao giờ đè Overlay Filmstrip.
    - Toàn bộ `just check` (`31` crates, `128/128` tests, `0` warnings), `verify_phase9_editor.py` (`4K`/`8K`/`16K` benchmarks + 3 OpenGL screenshots) và toàn bộ bộ non-regression `image-viewer` / `image-browser` đều **PASS**.

## Phase 10 — Dialog Footer Standard, Image Manager Refactor & Split into `tienv2i/photon` (`0.1.7-dev`)

- **Mục tiêu**: Chuẩn hóa thanh nút footer dialog (`Restore Default --- OK | Cancel | Apply`) cùng cơ chế nháp `deferred staged draft`, refactor toàn diện `image-browser` -> **`Photon Image Manager`** (`image-manager` / `manager-*` / `photon-image-manager*`), và chuyển toàn bộ 3 ứng dụng L3 sang repository **`tienv2i/photon`** phụ thuộc `tienv2i/photon-framework` qua Cargo Git dependency (bảo toàn lịch sử cũ trên `legacy` và `wip-legacy`).
- **Kết quả chính**:
  - **Dialog Footer & Deferred Staged Draft (`viewer-gui`, `manager-gui`, `editor-gui`)**: Tất cả 3 hộp thoại Settings áp dụng `DialogFooterSpec::restore_ok_cancel_apply`, thao tác widget chỉ cập nhật bản nháp cho đến khi bấm `Apply` hoặc `OK`; các hộp thoại phụ dùng `ok_cancel` / `close_only` phù hợp.
  - **Refactor `Photon Image Manager`**: Đổi tên trọn vẹn `crates/apps/image-manager/*`, `manager-{protocol,core,host,headless,cli,gui}`, packaging `io.github.tienv2i.Photon.ImageManager*`, config `~/.config/photon-image-manager[-dev]/config.json`, và `ToolbarAction::BackToManager` (`Back to Photon Manager`, giữ `#[serde(alias = "back_to_browser")]` tương thích ngược ở `viewer-protocol`).
  - **Tách Repository & Kiểm chứng Trực tiếp trong `tienv2i/photon`**: Tạo nhánh `wip-legacy` + `legacy` (`8422969`), đưa bộ suite L3 lên `main`, trỏ `fw-*`/`comp-*` sang `https://github.com/tienv2i/photon-framework.git` (kèm `[patch]` mẫu trong `.cargo/config.toml`), pass toàn bộ `just check` + build + 5 script E2E trực tiếp tại `/home/huynhat/Projects/photon`.

## Phase 10.2 — Editor Panel nhiều tab & sidebar full-height (`0.1.7-dev`)

- **Mục tiêu**: Cho phép một panel right sidebar mang nhiều tab trên title, chuyển Tool Options thành panel tab `<Tên công cụ> Options` đứng chung `History`, và chỉnh sidebar ưu tiên mở rộng hết chiều cao, không tự float.
- **Kết quả chính**:
  - **`comp-egui-kit::sidebar` (L2)**: `SidebarPanelTab` + `SidebarPanelSpec::tabs` + `sidebar_panel_tabbed` / `floating_panel_tabbed`; tab hover + gạch chân accent, `active_tab` tự kẹp, `tab_rects` trong `SidebarPanelOutcome` cho automation; close/pin/float/collapse/kéo title giữ nguyên (`31/31` unit tests).
  - **Editor**: Bỏ Tool Options bar dưới document tabs; right dock gom tab động **`Move Options` / `Hand Options` / ... + `History`** (nội dung dời sang `right_panels.rs`), persist `active_utility_tab` tương thích `ui_state.json` cũ. Chiều cao panel tính từ dock thật nên 2 panel chia đều & lấp đầy dock; floating cũ được hạ về dock khi nạp, floating chỉ còn là thao tác chủ động qua nút header.
  - **Kiểm chứng**: GUI thật XWayland `1.25×` qua IPC `debug screenshot`/`ui-tree`/`ui-action`: click tab History đổi body, chọn Hand đổi nhãn `Hand Options`, full-height ở 1920×988 và 1024×620, Dark + Light; `just check` PASS cả `photon-framework` và `photon`, `Cargo.lock` pin `photon-framework#ee90e2b`.

## Phase 10.3 — Command Wrappers, Window Resize/Wake-Up/Restore & Docs Normalization (`0.1.7-dev`)

- **Mục tiêu**: Bổ sung bộ command wrapper (`new-app`, `build`, `test`, `run`, `dev`, `check`), nối các lệnh `debug resize` / `debug wake-up` / `debug restore` / `debug unmaximize` + MCP tools trên nền `WindowCommandController` của `photon-framework`, chuẩn hóa tài liệu `docs/` và thu gọn `WALKTHROUGH.md`.
- **Kết quả chính**:
  - **Command Wrappers (`scripts/app.py`, `scripts/check_deps.py`, `justfile`)**: Tự động nhận diện app L3 mới trong `crates/apps/*`, thêm `just new-app <name>`, `just test`, `just run`, `just dev`, giữ nguyên `install` / `install-dev` / `relink-dev`.
  - **Window Control (`viewer`, `manager`, `editor` CLI + GUI)**: Thêm `debug resize` (hỗ trợ `px`/`pt`, tự gỡ Maximize/Fullscreen trên Wayland trước khi đổi cỡ và xác nhận hội tụ), `debug wake-up`, `debug restore`, `debug unmaximize`, MCP tools `*_resize_window` / `*_window_control`, và alias `window-root` qua `PerformAction`.
  - **Chuẩn hóa Giao diện (9 UI Rules + Quy ước màu 3 tầng & Spacing/Border Model)**: Editor right dock chuyển sang **Seamless IDE Dock** (`SidebarDockStyle::Seamless` + `PanelChrome::Seamless` + `sidebar_seamless_splitter` overlay, `0pt` gap, single `1pt` divider, bỏ outer sidebar scrollbar khi bung panel + header `30pt`, `layer_controls_reserve` giữ controls `>= 8pt` trên đáy panel, `Layers` & `History` full-width rows, floating vẫn giữ `Card`), top menu/doc-tabs/status bar dùng hairline liền mạch + attached tabs; `labeled_scrubber` `< [num] >` đồng đều `22pt`; Manager `Explorer` full-height `sidebar_spring`, empty-folder wrapper full-height giữ inset `>= 12pt`, root `clear_color = bg_app` + wrapper `CentralPanel` & sidebar `CardTransparent` đồng màu `bg_app` (`#141619`/`#f3f4f6`), chỉ khối chức năng giữ `bg_surface`; Viewer & Manager bảo toàn **Card Model** (`>= 8pt` gutter); kiểm chứng Dark/Light ở `1920×988` & `1200×775` (DPI `1.25×`), `Cargo.lock` khóa `photon-framework#e898bae`.
  - **Docs & Archive**: Chuẩn hóa `README.md`, `AGENTS.md`, `docs/{ARCHITECTURE,CLI,STATE,HANDOFF,TEST-REPORT}.md`, xoay vòng lịch sử cũ vào `docs/archive/walkthrough-archive.md`.

## Phase 10.6 — Hoàn thiện UI/UX Đa Ứng dụng, Toolbar HUD, Plugins Tab & OCR Redesign (`0.1.7-dev`)

- **Ngày**: 2026-12-01 · **Nhánh**: `main` @ `eefe01e`
- **Mục tiêu**: Triển khai toàn bộ `T1–T5`, `T12`, `T14–T23` và đồng bộ tài liệu (`T21`), tạm ngưng `T6–T11` theo yêu cầu người dùng.
- **Kết quả chính**:
  1. **Toolchain & CI (`T14`)**: ghim `rust-toolchain.toml` (`1.100.0`) + `rustfmt.toml`, bổ sung `imagemagick` vào `.github/workflows/ci.yml`, format đồng nhất toàn workspace.
  2. **L2 Dialogs, Wayland Focus & Shared Promotion (`T4`, `T15`, `T20`)**:
     - Hợp nhất `window_focus::{WindowFocusHelper, launch_companion_app_with_activation}` (`XDG_ACTIVATION_TOKEN`) lên `comp-egui-kit`, bỏ `window_focus.rs` trùng trong Viewer/Manager và gắn thêm cho Editor.
     - Sửa `modal_dialog*` / `settings_dialog` / `SizeBinding` / `color_picker_dialog` (Quy tắc UI 10–13), promote `CommonUiPrefs`, `CommonAppearanceConfig`, `ThumbnailTexturePool` (Viewer), `format_bytes`, và helpers L1 (`fw-storage`, `fw-protocol`).
  3. **Settings 3 App, Tab `Plugins` & Auto-Close Menu Options (`T19`, `T22`, `T23`)**:
     - Đồng bộ GPU Acceleration / Min Window Size (Editor), `Pin`/`Spring`/`OrganizerHeight::Fill` (Manager/Editor), `FontChoice::CustomFile` cho cả 3 app, Quick Action `Print`, `To Top`/`To Bottom`.
     - Mở rộng `DEFAULT_SETTINGS_WIDTH = 620.0 pt` để thanh 5 tab không bị cắt khi vừa mở dialog.
     - Bổ sung Tab `Plugins` (index 4) thống nhất cả 3 app (`PluginSettingsHost` + modal `Order::Tooltip` cài thư mục/bật tắt/gỡ plugin & tải/huỷ/xoá AI model).
     - Thống nhất mọi menu Options/Workspace/Overflow cả 3 app dùng `stay_open_ids: &[]` để tự động đóng menu ngay sau khi chọn tính năng.
  4. **Viewer Toolbar HUD, Color Bake, Shortcuts & OCR Redesign (`T1–T3`, `T5`, `T16–T18`)**:
     - Hoàn tất Toolbar Placement `Top` / `Bottom` / Floating `HUD` (6 anchor, `Always`/`AutoHide`, `Ctrl+Shift+T`, `HUD Info Chip`, 0 idle repaint, test tránh va chạm).
     - Bổ sung `Apply`/`Reset` cho `Color & Light` (`save_edited_in_place` + `.bak`) và nối `ColorAdjustParams` vào `Export`/`Print`.
     - Sửa xung đột phím tắt 3 app, `CropDraft`, zoom `Ctrl+Scroll` Manhwa (`[0.2, 6.0]`), dọn dead code `EditTool::Transform`.
     - Tái thiết kế `OCR & Translate`: `[Region | Pointer]`, Options popover, 4 ComboBox (`OCR Model`, `Source`, `Target` kèm `-- None --` + Swap, `Engine`), split box `Original`/`Translated`, `plugin_job_progress_row`, và danh sách đồng bộ `Translation Regions` (`Vec<RegionOverlayEntry>`).
  5. **Hạ tầng kiểm chứng (`T12`)**: thêm `scripts/verify_window_guard.py` (`debug resize` + `[manual]` skip nếu VM ép cửa sổ hẹp) và đồng bộ 9/9 script `verify_*.py`.
- **Kiểm chứng**: `[auto]` — `just check` **PASS (4/4 cổng, 54 suites / 299 tests passed, 0 failed)**; `just build {viewer,manager,editor} --with-headless` **PASS**; **`9/9` script `verify_*.py` PASS** trên KDE Plasma Wayland (`1.25×`).

---

## Phase 10.6 — Chuyển hoá OCR & Translate thành Plugin Độc lập cho Viewer & Cơ chế Plugin Khái quát (`0.1.7-dev`)

- **Ngày**: 2026-12-03 · **Nhánh**: `main`
- **Mục tiêu**: Gỡ bỏ 100% mã nguồn/config/UI/CLI/MCP hardcode cho OCR & Translate khỏi Photon Image Viewer, thay bằng cơ chế plugin khai báo khái quát tại L1/L2/L3 và gói standalone plugin `plugins/ocr-translate` dành riêng cho Viewer (`"apps": ["viewer"]`).
- **Kết quả chính**:
  1. **L1 (`fw-protocol`, `fw-shell`)**: Bổ sung `PluginParamCondition` (`matches`), `PluginParamSpec::{option_labels, options_from_models, enabled_when, visible_when, swap_with, invalidates_active_job}`, `PluginRegionLabelsSpec`, `PluginOptionsMenuSpec::{separator_before, danger}`, `PluginActionResult::clear_regions`; thêm `PluginSettingsHost::new_for_app` và `PluginExtensionCatalog` lọc `target_app` để plugin Viewer-only không nạp hoặc lộ UI sang Manager/Editor.
  2. **L2 (`comp-egui-kit`)**: Nâng cấp `render_plugin_panel_body` (`PluginPanelViewModel`, `PluginParamField`, nút swap inline `swap_with`, trigger `Icon::Sliders` cho `panel_options` popover, region tool & split results) + `owned_popup_menu_with_options`.
  3. **Viewer (`protocol`, `core`, `host`, `headless`, `cli`, `gui`)**: Xoá `RegionOcrConfig`, `RegionToolKind`, `ViewerRegionOperation`, `region_panel.rs`, lệnh `region-ocr` và `viewer_region_job`. Thay bằng `ViewerQuickSlot` / `ExtensibleQuickActionId`, `ViewerUiState::open_plugin_panels`, `PluginHost::run_action`, `viewerctl plugin {list,run,cancel}`, `photon-image-viewer-headless --plugin`, MCP `viewer_plugin_action` (giữ nguyên **16 tool**), và `plugin_panel.rs` adapter dựng hoàn toàn từ manifest.
  4. **Standalone Plugin (`plugins/ocr-translate/`)**: Package độc lập `"id": "photon.ocr-translate"`, `"apps": ["viewer"]`, khai báo `models` (`rapidocr`, `paddleocr`, `tesseract`), `params` (`mode`, `source_language` ↔ `target_language`, `ocr_model`, overlay toggles), `contributions` (`ocr_translate` sidebar panel, `T` quick action, canvas context menu, options popover) + worker Python NDJSON hỗ trợ `invoke_action`/`run`/`cancel`, chuẩn hoá toạ độ về `geometry.source` và `argostranslate` cục bộ. Cập nhật `scripts/fixtures/plugins/ocr-translate` và `scripts/verify_viewer_ocr_translate.py`.
- **Kiểm chứng**: `[auto]` — `just check` (**4/4 PASS**: `check_deps.py`, `fmt`, `clippy -D warnings`, **54 suites / 299 passed**), `just build {viewer,manager,editor} --with-headless`, `unittest` cho `plugins/ocr-translate` (**6/6 passed**), `verify_viewer_ocr_translate.py`, `verify_e2e_and_bench.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase8_containers_and_streaming.py`, và screenshot live GUI với `PHOTON_PLUGIN_DIRS=plugins`.

---

## Phase 10.6 — Tối ưu Render Editor Canvas (8K–16K+ P1/P2/P3), Standalone Plugins & Dọn dẹp Tài liệu (`0.1.7-dev`)

- **Ngày**: 2026-12-03 · **Nhánh**: `main`
- **Mục tiêu**: Triển khai toàn bộ kế hoạch tối ưu render & live preview cho Editor Canvas trên ảnh cỡ lớn (`8K–16K+`, nhiều layer), đồng bộ tài liệu và lưu trữ (archive) các kế hoạch/walkthrough đã hoàn tất.
- **Kết quả chính**:
  1. **P1 — Xoá UI Stall, Chống nháy & Tăng tốc CPU (`editor-core`, `comp-egui-viewport`, `editor-gui`)**:
     - Thêm `DocumentRenderSnapshot` (clone refcount `Arc`, nhả `doc_store.read()` trong `< 0.1 ms`), UI thread kiểm tra `read()` trước khi lấy `write()` để drain dirty tiles.
     - Thêm `CancelToken` cooperative cancellation trước mỗi `256×256` tile.
     - Viết lại `blend.rs` theo tile-aligned scanline blitting (0 `HashMap` lookup trong vòng lặp pixel + fast-path `BlendMode::Normal`) và `assemble_padded_gpu_tile_1to1` copy theo scanline.
     - Chuyển LRU ở `CpuCompositeCache` và `TiledViewportPool` sang lazy-delete O(1); thêm `mark_canvas_rect_stale` + `stale_visible_tiles` giữ tile GPU cũ tới khi tile mới sẵn sàng (`glTexSubImage2D` in-place, 0 flash); ưu tiên visible `TileJob` trước `OverviewJobKind::Subrect`; upload GPU theo time-budget (`<= 3 ms`, tối đa `12` tiles/frame).
  2. **P2 — Mipmap Tile Pyramid, LOD-Native Compositing & `rayon` (`pyramid.rs`, `compositor.rs`, `canvas_stage.rs`)**:
     - Thêm `TileMipCache` content-addressed (`(ptr_id, revision)`) lười & cục bộ cho cả `TiledSurface` và `TiledMask` (`MoveLayer`/`Opacity`/`BlendMode` tái sử dụng 100% mipmap, `0` rebuild).
     - Composite song song bằng `rayon` trực tiếp tại `LOD k` (Overview 16K chỉ blend `<= 16` tiles tại `ov_lod` thay vì `4096`).
     - Thêm 2-phase interactive/idle scheduling trong `canvas_stage.rs` (trì hoãn prefetch ring và off-LOD overview trong lúc kéo `MoveLayer`).
  3. **P3 — 3-Tier Layer Stack Projection Cache (`compositor.rs`)**:
     - Tự động tách `Below` (`0..group_start`) + `Active Clip-Group` + `Above` (khi tầng trên toàn `BlendMode::Normal`) trên tài liệu `>= 3` layer.
  4. **Dọn dẹp & Archive**: Di chuyển 6 bản kế hoạch đã hoàn tất sang `docs/archive/plans/` (chỉ giữ backlog hiện hành `docs/plans/technical-debt-and-remaining-work.md`), cập nhật đồng bộ `README.md`, `AGENTS.md`, `docs/{ARCHITECTURE,COMPONENTS,STATE,HANDOFF,WALKTHROUGH}.md` và xoay vòng `WALKTHROUGH.md` bằng `scripts/archive_walkthrough.py`.
- **Kiểm chứng**: `[auto]` — `just check` **PASS 4/4** (`check_deps.py`, `fmt --check`, `clippy -D warnings`, **54 suites / 316 passed / 0 failed**), `just build editor --with-headless && python3 scripts/verify_phase9_editor.py` **PASS** (`0` idle GPU uploads, `0` pan/zoom recomposites, `0` journal divergences, `open_4k_ms = 26.07 ms`).

---


## Phase 10.4 — Viewer Sidebar/SnapFit, Companion Apps, Grouped Quick Actions & Editor Clipboard (`0.1.7-dev`)

- **Mục tiêu**: Đồng bộ màu docked sidebar Viewer với background viewport, sửa công thức startup `AutoFit` tôn trọng `min_width_pt`/`min_height_pt`, bổ sung nút `Edit` + nhóm `QuickGroup`/`ActionGroup`/`NavGroup` cho Viewer, cấu hình Companion Applications xuyên suốt 3 app, và cơ chế Clipboard + menu chuột phải canvas + `Paste Options` cho Editor.
- **Kết quả chính**: Viewer `SidebarDockStyle::CardTransparent`, `CompanionAppMode`/`CompanionAppSpec` trên cả 3 app, Editor `SharedClipboardSlot` + canvas context menu + `Paste Options`.
- **Kiểm chứng**: `[auto]` — `just check` & `cargo check --locked --workspace --all-targets` PASS.

---

## Phase 10.5 — Chuẩn hoá tài liệu & Baseline `0.1.7-dev` trên `main` (`0.1.7-dev`)

- **Ngày**: 2026-12-01 · **Nhánh**: `main` @ `9603a72`
- **Mục tiêu**: Viết lại toàn bộ tài liệu cho khớp **mã nguồn thực tế**, bổ sung tài liệu cấu hình còn thiếu, và đo lại baseline kiểm thử sau khi L1/L2 được đưa về in-repo `path` dependency.
- **Kết quả chính**:
  1. **Baseline sạch**: `cargo clean` → `python3 scripts/app.py install-dev all --with-headless` **PASS**; `cargo test --workspace` → **283 passed / 0 failed**.
  2. **Đính chính kiến trúc & số liệu thực tế**: L1 (`fw-*`, 8 crate) + L2 (`comp-*`, 5 crate) nối qua `path =`; `viewerctl formats` = **21 nhóm / 61 đuôi / 48 MIME**; `ViewerQuickActionId::ALL` = **32 mục**.
  3. **Tài liệu viết lại / mới**: `README.md`, `README.dev.md`, `docs/{CONFIG,ARCHITECTURE,CLI,COMPONENTS,STATE,HANDOFF,TEST-REPORT}.md`, `docs/plans/technical-debt-and-remaining-work.md`.
- **Kiểm chứng**: `[auto]` — `check_deps.py` + `clippy -D warnings` + `cargo test --workspace` PASS; phát hiện nợ `cargo fmt` (`T14`, đã xử lý ở đợt sau).

## Phase 10.8 — Editor Text / Vector / Adjustment Layers, Filters, Free Transform, Align & UI Polish (`0.1.8-dev`)

- **Ngày**: 2026-12-04 · **Nhánh**: `main` (trên nền `1d380d4`)
- **Mục tiêu**: Hoàn thiện bộ công cụ cốt lõi của Photon Editor (`Text`, `Vector/Shape/Pen/PathSelect`, `Adjustment Layers`, `Auto Tone/Contrast/Color`, `12 Adjustments`, `10 Spatial Filters`, `Free Transform`, `Align/Distribute`), nâng cấp 25 icon SVG `comp-egui-kit`, sửa lỗi tương tác Layers/Menu/Selection preview, và lập kế hoạch UX tiếp theo.
- **Kết quả chính**:
  1. **Protocol, Core & CLI (`editor-protocol`, `editor-core`, `editor-cli`)**:
     - Thêm `filters.rs` (histogram, Auto Tone/Contrast/Color, Fritsch-Carlson monotonic spline Curves, Levels, 12 Adjustments, 10 deterministic zero-seam Spatial Filters, Selection feather blend, Mask target), `text.rs` (`ttf-parser` outline rasterizer + `.ora`), `vector.rs` (`geometry_to_bezier_path`, `vector_item_bounds_local`), `transform.rs`, và `LayerContent::Adjustment` (0 tile RAM, mask + clipping + LOD + 3-Tier Projection Cache).
     - Nối CLI `add-text-layer`, `add-adjustment-layer`, `auto`, `adjust`, `filter`, `align`, `distribute`; thêm auto-naming theo hình (`Rectangle 1`, `Star 1`…) và `AddVectorItem.force_new_layer`.
  2. **L2 & GUI (`comp-egui-kit`, `editor-gui`)**:
     - Thêm 25 SVG icon `24×24` trong `comp-egui-kit/src/icons.rs`, đặt `selectable_labels = false` trong `theme.rs` & `widgets.rs`.
     - Thêm `filter_dialogs.rs` (modal Rule #15–#16: `transparent_backdrop: true`, `auto_fit_height: true`, `[Live Preview] --- [Apply | Cancel]`, Curves 256×256 + Histogram, giữ viền Selection marching ants trên lớp preview); chuyển `Adjustments` & `Auto` sang menu `Filter`.
     - Sửa Layers panel (full-row selection, thanh đáy chia đều, nút `+` popover chọn loại layer), sửa lỗi cursor trên menu dropdown, và hoàn thiện `vector_transform_overlay.rs` (8 resize handles, smart handles, Bézier anchor/handle drag, `Shift+Click` add anchor, `Alt+Click` Corner↔Smooth, `Convert to Path`, Live Shape Properties Inspector).
  3. **Planning & Versioning**:
     - Bump workspace version `0.1.7-dev` → `0.1.8-dev` (`Cargo.toml` + `Cargo.lock`).
     - Thêm [`docs/plans/editor-tools-select-and-dock-plan.md`](plans/editor-tools-select-and-dock-plan.md) và đồng bộ `AGENTS.md`, `README.md`, `README.dev.md`, `docs/{STATE,HANDOFF,CLI,COMPONENTS,ARCHITECTURE,CONFIG,WALKTHROUGH}.md`.
- **Kiểm chứng**: `just check` **4/4 PASS** + `verify_phase9_editor.py` **PASS** (`16k_sparse_50` = `17.84 MiB` RSS, `0` idle GPU uploads, `0` pan/zoom recomposites, `gui_frame_ready_ms = 44.05 ms`); sau cập nhật vector handles & docs: `python3 scripts/check_deps.py` **PASS**, `fmt --check`, `clippy -D warnings`, và unit tests `editor-core`/`editor-gui` **PASS**.

---

## Phase 10.6 — Editor Masked Layer chuẩn Photoshop, Layer/Tab Context Menus & Rename Tab/File/Layer (`0.1.7-dev`)

- **Ngày**: 2026-12-03 · **Nhánh**: `main`
- **Mục tiêu**: Hoàn thiện cơ chế Masked Layer chuẩn Photoshop (focus `Pixels`/`Mask`, `Reveal/Hide All & Selection`, `Link/Unlink`, `Apply`, `Invert`, `Transfer` 0-byte CoW, `Solo`/`Rubylith`), menu chuột phải 3 ngữ cảnh trên Layers Panel + Tab Bar context menu + đổi tên Tab/File/Layer (`F2`).
- **Kết quả chính**:
  1. **Protocol & Core (`editor-protocol`, `editor-core`, `editor-host`)**: Thêm `LayerMaskMode`, `LayerEditTarget`, `AddLayerWithOptions`, `AddLayerMask { mode }`, `ApplyLayerMask` (CoW `TilePixelDelta` + gỡ mask 1 bước Undo), `InvertLayerMask`, `SetLayerMaskLinked`, `MoveLayerMask` (gesture coalescing), `SetLayerEditTarget`, `LoadSelectionFromMask`, `TransferLayerMask`, `SoloLayerVisibility`, `RenameDocument`, `RenameDocumentFile`; `FillSelection`/`ClearSelectionPixels` hỗ trợ target `Mask`; `TiledMask::render_thumbnail` (`48×48` lazy) và `sample_canvas_preview_rgba` (Solo/Rubylith); chặn clip layer đáy (`cannot_clip_bottom_layer`).
  2. **CLI (`editor-cli`)**: Nối đủ 12 lệnh mới vào `photon-image-editorctl` và tự động hỗ trợ qua MCP `editor_dispatch`.
  3. **GUI (`editor-gui`)**:
     - Layers Panel chuẩn `[Eye] [Layer Thumb] [Link] [Mask Thumb] [Name] [Lock]`, viền focus `Pixels`/`Mask`, dấu `X` đỏ khi disable mask, thụt lề `↳` + gạch chân clip-base, `Shift+Click` chọn dải, `Alt+Click` mắt Solo / seam clipping / mask Solo, `Ctrl+Click` Layer/Mask thumb nạp selection, kéo-thả mask (`Alt+Drag` copy), nút `Add Mask` không xóa nhầm mask; sửa lỗi `.interact(Sense::click())` đè click widget con trong dòng Layer/Background.
     - Menu chuột phải 3 ngữ cảnh (`Layer` + `PluginContextTarget::EditorLayer`, `Mask`, `Background`), Top Bar `Layer > New ▸` / `Layer Mask ▸` / `Arrange ▸`, modal `New Layer…` (`Ctrl+Shift+N`), phím tắt `Ctrl+Shift+Alt+N`, `Ctrl+I` (đảo mask), `\` (Rubylith), `F2` (Rename Layer, auto-focus).
     - Tab Bar context menu (trên toàn bộ tab + vùng trống tab bar): `Rename Tab…` (double-click), `Rename File…`, `Copy Path`, `Close`, `Close Others`, `Close to the Right`, `Close All`, đồng bộ lên `File` menu.
     - Canvas hiển thị cached Mask Solo / Rubylith (`0` idle GPU uploads) và Move Tool di chuyển riêng mask khi Unlinked + focus Mask.
- **Kiểm chứng**: `[auto]` — `just check` **PASS 4/4** (**54 suites / 361 passed / 0 failed**), `just build editor --with-headless` + `python3 scripts/verify_phase9_editor.py` **PASS 3/3** (`sparse_16k_empty_bytes = 0`, `journal_divergences = 0`, `idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`, `open_4k_ms = 33.5 ms`).

## Phase 10.7 — Editor Crop / Brush / Eraser / Eyedropper, Image/Canvas Size & Planning (`0.1.7-dev`, working tree)

- **Ngày**: 2026-12-03 · **Nhánh**: `main` (chưa commit, trên nền `2543976`)
- **Mục tiêu**: Mở khoá nhóm công cụ `Crop`, `Brush`, `Eraser`, `Eyedropper`, đồng bộ `Image Size…` / `Canvas Size…` / `Canvas Background` theo chuẩn `SizeBinding` L2, và lập kế hoạch kiến trúc cho hệ thống **Transform**.
- **Kết quả chính**:
  1. **Protocol, Core & CLI (`editor-protocol`, `editor-core`, `editor-cli`)**:
     - Thêm `EditorResample`, `BrushKind`, `BrushStrokeParams`, `ResizeImage`, mở rộng `ResizeCanvas` (`anchor_x`, `anchor_y`, `background`); kích hoạt `EditorTool::{Crop, Brush, Eraser, Eyedropper}` trong `is_implemented_phase9()`.
     - Bổ sung [`brush.rs`](../crates/apps/image-editor/core/src/brush.rs): engine vẽ Brush/Eraser dùng LUT falloff 257 phần tử (`0` `sqrt`/`powf` trong inner loop), cắt 3 chiều (`dab_bbox ∩ canvas ∩ selection`), tích luỹ `stroke_alpha` chống đốm ở mọi mức Opacity/Flow, khớp từng bit giữa live GUI (`begin`/`append`/`commit_live_brush_stroke`) và `ApplyBrushStroke` headless (`Layer Pixels` / `Layer Mask` / `Quick Mask`), kèm `sample_document_color` cho Eyedropper.
     - Bổ sung subcommand `crop-canvas`, `resize-canvas`, `resize-image`, `brush-stroke` vào `photon-image-editorctl`.
  2. **L2 & GUI (`comp-egui-kit`, `editor-gui`)**:
     - Nâng cấp `SizeBinding` (`can_toggle`, `set_blank`, `set_pixels_preserving_ratio`) và đồng bộ dialog `Image Size…` (`Ctrl+Alt+I`), `Canvas Size…` (`Ctrl+Alt+C`), `Crop` (`C`, handle + ratio presets), `Brush`/`Eraser` (`[`, `]`, `Shift+[/]`, `0..9`, `Alt+Right-Drag` HUD), `Eyedropper` (`I`), và `Image > Crop Tool / Image Size…` trong `top_bar.rs`.
  3. **Tài liệu & Kế hoạch (`docs/`)**:
     - Bổ sung [`docs/plans/editor-transform-plan.md`](plans/editor-transform-plan.md); đồng bộ `README.md`, `README.dev.md`, `docs/{CLI,STATE,HANDOFF,ARCHITECTURE,COMPONENTS,WALKTHROUGH}.md`.
- **Kiểm chứng**: `[working tree — chưa chạy full check]` (chưa chạy lại `just check` / `verify_phase9_editor.py` sau các thay đổi code ở working tree; mốc đã kiểm chứng gần nhất vẫn là `2543976` ở Phase 10.6).

---

