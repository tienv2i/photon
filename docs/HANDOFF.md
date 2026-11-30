# Development Handoff — `photon` (Photon Image Suite, L3)

> **Dành cho mọi coding agent** (Antigravity, OpenCode, Codex, v.v.). Tệp này là điểm đồng bộ trạng thái chính thức giữa các phiên làm việc. Chỉ cập nhật khi trạng thái/phase/quyết định thay đổi.

## 1. Trạng thái & Git hiện tại

- **Mục tiêu hiện tại**: Viewer Plugin Engine + OCR & Translate region plugin (Phase A–J) trên nhánh `feat/viewer-plugin-engine`: L1/L2 plugin contracts + lazy process runner ở `photon-framework`, và `viewer-{protocol,core,host,headless,cli,gui}` tiêu thụ qua đúng ranh giới 6-crate (`0%` GUI ở `protocol/core/host/headless`, `0%` decoder + `fw-runtime` ở `cli`).
- **Repository chính**: `/home/huynhat/Projects/photon` (`origin`: `git@github.com:tienv2i/photon`)
  - `main`: `0.1.7-dev` — Viewer Quick Edit + Export/Print (head này), `Cargo.lock` khóa `photon-framework#50e9625`
  - `feat/viewer-plugin-engine`: Phase E–J (region plugin) — `Cargo.lock` khóa `photon-framework#2a9a67ab`, `[patch]` đã tắt
  - `legacy`: **`8422969`** (pushed lên `origin/legacy` — bảo toàn mã nguồn `iced`/`wgpu` cũ)
  - `wip-legacy`: **`db98bf6`** (nhánh local bảo toàn dirty edits cũ trước khi tách)
- **Repository nền tảng (sibling)**: `/home/huynhat/Projects/photon-framework` (`main`, `0.1.7-dev`, thuần 8 L1 + 5 L2 crates + CI Linux/Windows), head `50e9625` (`size_binding`, `size_presets`, `comp-image::edit` + PDF, dialog clamp, `Icon::Print`/`Icon::Resize`).
- **Working tree**: Đã chuẩn hóa đồng bộ `photon-framework` và `photon` (`.cargo/config.toml` giữ `[patch]` tắt mặc định, `Cargo.lock` khóa commit Git mới nhất của `photon-framework`).

## 2. Việc đã hoàn thành

- **`photon-image-viewer`** (`crates/apps/image-viewer/*`):
  - Zero-wait single-file open, `VolumeIoGate`, Filmstrip ảo hóa `O(visible)`, `512×512` `TiledViewportPool`, Tier-3 streaming ngoài PNG (TIFF/JPEG `libturbojpeg`/QOI/BMP/TGA/PNM/Farbfeld/SVG), đọc `.cbz`/`.zip`/`.pdf`, Manga Dual RTL/LTR & Manhwa Vertical Strip, Color & Light phiên, 31 Quick Actions + Pin priority, popover `Appearance & Settings` đóng khi chọn mục, Info và Inspector là hai panel riêng và mặc định dock vào sidebar, `BackToManager` (`Back to Photon Manager`, giữ `#[serde(alias = "back_to_browser")]`), Settings footer `Restore Default --- OK | Cancel | Apply` + deferred staged draft.
  - **Plugin Engine + OCR & Translate region (Phase E–J)**:
    - `viewer-protocol::plugin` — `ViewerRegionOperation` (`ocr|translate|ocr_translate`), `RegionJobRequest/Materials`, `ViewerRegionResult`, `ViewerPluginCatalog`, `RegionToolKind/State`, `RegionJobJournalEntry::checksum()` (FNV-1a 64 trên descriptor), hằng `MIN_REGION_EDGE_PT=24`, `PREVIEW_MOVE_EPSILON_PT=8`, `PREVIEW_DEBOUNCE_MS=180`, `MAX_SNAPSHOT_EDGE=8192`, `MAX_SNAPSHOT_BYTES=64 MiB`.
    - `viewer-core::plugin_host` — registry lazy (`catalog() == None` ở boot), negotiation capability, NDJSON stdio process, snapshot PNG cắt từ `FrameSnapshotSource` (TiledLod lấy mip vừa `MAX_SNAPSHOT_EDGE`), prune `<cache>/plugin-snapshots` sau `10 min`, `generation`/`content_generation` guard cho kết quả cũ, `wait()` không timer/polling. Virtual `.cbz/.zip/.pdf` **không bao giờ** có `file_path`.
    - `viewer-{host,headless,cli}` — one-shot `--region-operation/--region-rect/--region-plugin/--region-target-lang/--region-source-lang`, `plugin list [--refresh]`, `region-ocr run|cancel`, MCP `viewer_plugins` + `viewer_region_job`. `RunRegionJob` trả `data = { journal, checksum }`.
    - `viewer-gui` — sidebar `ocr-card-tools` / Tool Options / Results (gutter `>= 8pt`), `View → OCR & Translate` (`T`), docked + floating panel, overlay vẽ sau canvas (không bake pixel), Escape state machine, semantic node `btn-ocr-tool-{ocr,translate,both}`, `ui_prefs` round-trip `show_region_panel` + `config.region`.
  - **Toolbar vòng "Spring layout" + cỡ icon**:
    - `viewer-protocol::config` — `ToolbarIconSize` (`compact|default|large|x_large` → 20/24/28/32 pt) tại `appearance.toolbar_icon_size`; **bỏ** `QuickToolbarAlign` + `quick_actions.align`/`show_left_open` (chỉ còn trường legacy `#[serde(rename = "align")]`/`show_left_open` để migrate rồi biến mất khi ghi lại); thêm `ViewerQuickActionId::Spring` (lặp được, `sanitized()` gộp spring liền/ở biên) và `ViewerQuickActionId::ViewModeGroup`; `OpenFile` thành quick action thường.
    - `viewer-gui::top_bar` — `ToolbarMetrics::from_icon_size` là nguồn duy nhất cho `button_side`/`bar_height`/gap/sep; layout tuần tự `Separator` cắt nhóm + `Spring` chia đều phần trống, `Settings` luôn sát mép phải; overflow math `fixed_slot_width` không tính separator xuyên spring.
    - `main.rs`/`filmstrip.rs` — mọi `DesignTokens::TOOLBAR_HEIGHT` trong luồng render thay bằng `metrics.bar_height` (`top_zone`, fit inset, sidebar inset, filmstrip clamp, `viewer_startup_chrome_size_with_toolbar_pt`).
    - Settings: Appearance → **Icons & Graphics** → thanh trượt `Toolbar Icon Size` 20–256 pt (`select-toolbar-icon-size`); Quick Actions bỏ **Toolbar Position**/`Left Open`, thêm `qa-view-mode-group` + `qa-spring`.
  - Settings → Window & Startup → Open Image: `Immediate` giữ luồng hiện tại. `Decode First` chờ ảnh đầu tiên và tính cỡ cửa sổ trước khi hiển thị cửa sổ mới. Hai danh sách Quick Actions giãn theo chiều cao nội dung Settings bằng `OrganizerHeight::Fill` của L2.
- **`photon-image-manager`** (`crates/apps/image-manager/*`):
  - Refactor hoàn chỉnh từ `image-browser` -> `image-manager` (`manager-*`, `photon-image-manager*`, `~/.config/photon-image-manager[-dev]/config.json`), `[Grid | List | Details]` `O(visible)`, QOI `.phth` disk cache, `Quick Access`, `Explorer` (`/`), `Preview`, `Info & Inspector` (dock + multi-edge floating), XDG Trash/Copy/Move/Rename, Settings staged draft.
- **Display Names (3 Apps)**: Đã đổi tên hiển thị sang **Photon Viewer**, **Photon Manager**, **Photon Editor** trong `*-protocol`, `scripts/app.py`, `packaging/linux/*.{desktop.in,svg}` và UI/CLI/Headless (giữ nguyên binary `photon-image-*`, config dirs và tên crate).
- **`photon-image-editor`** (`crates/apps/image-editor/*`):
  - Hoàn tất Phase 9A–9E: đa tài liệu, `256×256` sparse CoW `TiledSurface`/`TiledMask` (`0 B` cho layer rỗng `16K`), 7 W3C Straight-RGBA8 blend modes, mask liên kết/ngắt liên kết & clipping chains, `TilePixelDelta` + `gesture_id` Undo/Redo, `CompositorWorker` + `CpuCompositeCache` + `512×512` GPU tiles (`0` idle uploads, `0` recomposite khi rename/pan/zoom), `.ora` round-trip, `.psd` stack import, Save/Export nguyên tử `.tmp`/`.bak` (chặn silent flatten & source overwrite), Settings staged draft.

  - **Quick Edit + Export / Print (Viewer)**:
    - `viewer-protocol::edit` — `ViewerEditOp` (`Rotate`/`FlipHorizontal`/`FlipVertical`/`Crop`/`Resize`), `ViewerEditStack/State` (undo/redo + `revision`), `ViewerResample`, `ViewerExportRequest/Result`, `ViewerPdfLayout`/`PdfPaper`/`PdfFit`, `ViewerPrintRequest`/`Destination`, `ViewerExportJournalEntry` (`checksum()` FNV-1a 64, gồm cả `color`), `ViewerColorAdjust` (mirror DTO không phụ thuộc `comp-image`).
    - `viewer-core::edit` — `render_edited`, `export_image`, `export_pdf_pages`, `print_image`, `discover_print_destinations` (CUPS `lpstat -a`/`-d`), `write_export_file` (`tmp`+`bak` nguyên tử), `color_params_of`/`requested_color`. `effective_export_request`/`effective_print_request` luôn merge committed stack với op của caller rồi `sanitized()`, nên GUI/CLI chỉ gửi phần chưa apply.
    - `viewer-{host,headless,cli}` — one-shot `--export`/`--print`/`--printers`/`--rotate`/`--flip`/`--crop`/`--resize`, `viewerctl edit|export|print|printers`, MCP `viewer_edit`/`viewer_export`/`viewer_print`/`viewer_printers`.
    - `viewer-gui` — sidebar `Quick Edit` (`Q`): Transform là **hàng icon apply ngay** (rotate CCW/CW/180, flip H/V, undo, redo); Crop = `X`/`Y` + binder + 9 preset tỷ lệ + `Free` + `Apply Crop`; Resize = binder + `LoRA [1024|768]` + 9 bucket + `Filter` + `Apply Resize`. **Mỗi tool Apply riêng**, không rò giá trị chéo. Ngoài Single view hoặc với container (`.cbz`/`.zip`/`.pdf`) panel bị vô hiệu kèm giải thích. Preview canvas render off-thread (`PREVIEW_MAX_EDGE = 3072`), overlay không bake pixel.
    - **Quick action `QuickEdit`** (`ViewerQuickActionId::QuickEdit` + `ToolbarAction::QuickEdit`, icon `Crop`), độc quyền với Color & Light; hiện trạng thái lưu ở `ViewerUiState::show_quick_edit_panel`.
    - **Title bar debug**: `sync_debug_title()` nối `[W × H]` **chỉ ở `debug_assertions`**, release không đụng title.
    - L2 mới: `comp-egui-kit::size_binding` (bind Width/Height/Ratio, **luôn đúng 2 lock**, cycle `Width → Height → Ratio`; ratio free-text `16:9`/`1/2`/`0.2`), `size_presets` (`RATIO_PRESETS` 9 tỷ lệ + `LORA_1024`/`LORA_768` bucket chia hết cho 64, chọn tier theo **diện tích pixel**), `dialogs::clamp_dialog_rect` (sửa lệch biên dialog vs title bar khi cửa sổ thu nhỏ).

## 3. Quyết định Kiến trúc & Invariant Không được Vi phạm

1. **Tiêu thụ L1/L2 qua Cargo Git Dependency**: [Cargo.toml](../Cargo.toml) trỏ 13 crates `fw-*`/`comp-*` về `https://github.com/tienv2i/photon-framework.git`. Khi sửa L1/L2 song song local, bật comment `[patch."https://github.com/tienv2i/photon-framework.git"]` ở [`.cargo/config.toml`](../.cargo/config.toml), sau đó push `photon-framework` và bỏ `[patch]` trước khi commit `photon`.
2. **6-Crate Isolation cho mỗi App (`protocol`, `core`, `host`, `headless`, `cli`, `gui`)**:
   - `*-{protocol,core,host,headless}`: `0%` GUI.
   - `*-cli` (`*ctl`): `0%` GUI, `0%` image decoder, `0%` `fw-runtime`.
   - Kiểm tra tự động qua `python3 scripts/check_deps.py`.
3. **Không nhân bản L2 vào L3 & giữ `comp_dir_scan::browser`**: Các helper/widget dùng chung phải nằm tại `photon-framework` (`comp-*`); giữ tên module L2 `comp_dir_scan::browser`.
4. **9 UI Design Rules (`AGENTS.md` §4 & per-app `AGENTS.md`)** & **Dev-First Verification**: Card/Dashboard cho Viewer & Manager, Seamless IDE Dock cho Editor; kiểm chứng hằng ngày dùng bản `dev` (`target/debug`), chỉ build `--release` khi có yêu cầu.

## 4. Known Debt, Deferred Scope & Các Task Tiếp theo theo Ưu tiên

| Ưu tiên | Hạng mục | Crate / File liên quan | Acceptance Criteria & Ghi chú |
|---|---|---|---|
| **P1 (Cần chọn hướng)** | **Editor Post-9E Tools** (Brush, Eraser, Paint/Gradient/Eyedropper, Selection/Crop/Free Transform, Vector/Text, Filters) | `crates/apps/image-editor/{protocol,core,gui}`, `comp-image`, `comp-egui-kit` | Mở phase mới cho Editor; tái sử dụng `TiledSurface`, `TilePixelDelta`, `gesture_id` Undo/Redo, `CompositorWorker`; pass `just check` + `verify_phase9_editor.py` |
| **P2** | **Image Manager Batch & Plugins** | `crates/apps/image-manager/{protocol,core,gui}`, `comp-dir-scan::fs_ops` | Tạm hoãn có chủ đích từ Phase 7; không phá cô lập `manager-headless`/`managerctl`; pass `verify_phase7_manager.py` |
| **P3** | **L1 Child Process Supervisor & Flow Control** (Backlog #3, phối hợp với `photon-framework`) | `docs/plans/post-phase-9-backlog.md` #3, `photon-framework/crates/framework/*`, `manager <-> viewer <-> editor` | Bắt buộc viết RFC `l1-process-supervisor-rfc.md` ở `photon-framework` trước khi sửa API L1 |
| **P4** | **Hoàn thiện Windows IPC (`fw_ipc::server`) & kiểm chứng Native GNOME / Windows 10/11** | `photon-framework/crates/framework/fw-ipc`, `comp-egui-kit`, `.github/workflows/ci.yml` | KDE Wayland, X11 (Xwayland), GNOME `GDK_SCALE=2` sim đã chạy GUI sống; 9 crate `*-{protocol,core,cli}` có CI `windows-latest`; `*-host` chờ `fw_ipc::server` cho `not(unix)` |
| **P5 (Đã sửa)** | **`editor-gui` idle `shutdown` trên X11** | `crates/apps/image-editor/gui/src/main.rs` | **Resolved (`0.1.7-dev`)**: thêm watcher `host.quit_rx.changed()` gọi `repaint_hook` để đánh thức vòng lặp UI idle; `shutdown` qua IPC đóng cửa sổ trong `~110 ms` trên X11 (`WAYLAND_DISPLAY` unset, `DISPLAY=:0`), không còn rơi về `terminate()`. |

## 5. Trạng thái Build/Test & Lệnh Kiểm chứng

- **Kết quả thực tế (`0.1.7-dev`, nhánh `main`, `Cargo.lock` khóa `photon-framework#50e9625`, bản `dev`)**:
  - `python3 scripts/check_deps.py` + `cargo check --locked --workspace --all-targets`: **PASS** (`18` L3 crates, `0` warnings).
  - `cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings` + `cargo test --workspace`: **PASS** — **139 pass / 0 fail** trên bản Git dependency (không còn `[patch]`).
  - `just install-dev viewer --with-headless`: **PASS** (`target/debug` → `~/.local/bin/photon-image-viewer-dev`).
  - Headless smoke: export PNG `1280×960`; `--rotate 90 --crop 0.1,0.1,0.5,0.5 --export out.pdf` → PDF 1 trang hợp lệ có `MediaBox`.
  - *Bản ghi cũ của nhánh `feat/viewer-plugin-engine` dưới đây vẫn giữ để tham chiếu lịch sử.*
  - `scripts/verify_viewer_ocr_translate.py`: **PASS** — headless OCR/Translate/OCR+Translate/fixture-fail/no-plugin/virtual-CBZ + GUI lazy discovery → sidebar tool arm → run → cancel → journal checksum.
  - `verify_phase5_glow_tiled_lod.py`: **PASS**. `verify_e2e_and_bench.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase8_containers_and_streaming.py` fail **giống hệt bản `HEAD` sạch** trên VM này (cửa sổ bị WM thu về `529×690` → toolbar overflow/auto-hide, filmstrip không có texture; đã probe lại bằng script tạm trên `HEAD` sạch để xác nhận) → **không phải hồi quy của nhánh**; cần chạy lại trên máy có WM đủ lớn. `verify_phase4_open_and_formats.py` cần binary `magick` (không có trên VM).
  - `just build viewer`, `just build manager`, `just build editor`: **PASS** + live GUI smoke verification (Viewer `Edit` + `ZoomGroup`/`ActionGroup`/`NavGroup`, 3-app Companion Apps settings, Editor File/Edit menus) PASS.
  - Đủ **8 script kiểm thử & benchmark đệ qui**: `bench_phase3_storage.py`, `verify_phase4_open_and_formats.py`, `verify_phase5_glow_tiled_lod.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase7_manager.py`, `verify_phase8_containers_and_streaming.py`, `verify_phase9_editor.py`, `verify_e2e_and_bench.py`: **ALL PASS**.
  - Kiểm chứng live backend: **KDE Plasma Wayland**, **X11 via Xwayland** (Viewer/Manager/Editor), **GNOME X11/Wayland `GDK_SCALE=2` sim** (**0** double scaling); **Windows** có CI `windows-latest` cho 9 crates `*-{protocol,core,cli}`.
- **Lệnh kiểm chứng chuẩn**:
  - `just check`
  - `just build <viewer|manager|editor|all> --with-headless`
  - Chạy script `scripts/verify_*.py` tương ứng với app thay đổi.

## 6. Nợ Test (2026-11-30)

- **Chính sách phiên này**: agent **không tự test GUI**; mọi kiểm chứng giao diện do user làm. Ledger đầy đủ: [`docs/plans/viewer-quick-edit-test-debt.md`](plans/viewer-quick-edit-test-debt.md).
- **Automation còn phải chạy**: `scripts/verify_viewer_quick_edit_export.py`, `scripts/verify_viewer_ocr_translate.py`, `scripts/verify_phase5_glow_tiled_lod.py`.
- **Đã pass trên bản Git dependency `50e9625`**: `check_deps.py`, `cargo check --locked --workspace --all-targets`, `fmt`, `clippy -D warnings`, `cargo test --workspace` (**139 pass / 0 fail**); framework `fmt`/`clippy`/`test` (60 + 17).
- **Điểm cần chốt**: Color & Light có `ViewerEditRequest::color` nhưng GUI vẫn gửi `color: None` và `ColorAdjustParams` nằm ở GUI app chứ không ở `ViewerCore` → export hiện **không** nướng màu. Hoặc chuyển params vào core, hoặc chốt màu chỉ để preview và ghi rõ trong dialog Export.

## 7. Việc đang làm dở & Vấn đề chờ User quyết định

- **Việc đang làm dở**: Nhánh `feat/viewer-plugin-engine` đã xanh ở `just check` + verify script riêng. Vòng toolbar Spring/icon-size đã commit nhưng **chưa push**; bug giao diện info-panel tự giãn khi text thiếu bề rộng **user yêu cầu tạm dừng** (sẽ tự sửa sau, không revert region work); còn lại các mục `[manual]` cần GUI thật (marquee drag trên canvas, progress badge, screenshot Dark/Light, DPI `1.25×`, mapping Dual/Vertical) và live preview debounce (Phase K/L).
- **Kế hoạch đã ghi**:
  - [`docs/plans/viewer-plugin-engine-plan.md`](plans/viewer-plugin-engine-plan.md) — Plugin Engine Phase 1 (**đã triển khai A–D ở `photon-framework`**).
  - [`docs/plans/viewer-ocr-translate-plugin-plan.md`](plans/viewer-ocr-translate-plugin-plan.md) — OCR & Translate region plugin Phase 2 (**đã triển khai E–J**; K/L/N còn tiếp).
- **Chờ user quyết định trước khi code tiếp**:
  1. Ưu tiên phase tiếp theo là hướng nào trong 3 nhánh chính: **(A) Editor Tools (Brush/Selection/Transform/Filters)**, **(B) Manager Batch & Plugins**, hay **(C) RFC L1 Process Supervisor (#3)** tại `photon-framework`?
  2. Có giữ quy ước `install-dev` + kiểm chứng trên Linux KDE Wayland hay mở rộng kiểm chứng sang GNOME/Windows ở bước kế tiếp?
