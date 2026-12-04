# Trạng thái Dự án — Photon Image Suite (`STATE.md`)

- **Phiên bản**: `0.1.8-dev` (`main` @ `1d380d4` + working tree, 2026-12-04)
- **Mô hình repo**: monorepo 3 tầng trong **một** workspace — L1 `crates/framework/fw-*` (9 crate, gồm `fw-mcp`),
  L2 `crates/components/comp-*` (5 crate), L3 `crates/apps/image-{viewer,manager,editor}` (18 crate).
  L1/L2 nối bằng `path` dependency; việc tách sang repo `photon-framework` **chưa thực hiện**.
- **Nguồn sự thật cho số liệu (2026-12-04)**: `just check` **PASS (4/4 cổng)** (`check_deps.py`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`) + `verify_phase9_editor.py` **PASS** trên bản `dev` (`16k_sparse_50` = `17.84 MiB` RSS, `0` idle GPU uploads, `0` pan/zoom recomposites, `0` journal divergences, `gui_frame_ready_ms = 44.05 ms`). Các chỉnh sửa tiếp nối trên vector handles / cursor / selection preview đã PASS `fmt --check`, `check_deps.py`, `clippy -D warnings`, và unit tests `editor-core` + `editor-gui`.

---

## 1. Trạng thái theo ứng dụng

### 1.1 Photon Viewer — `crates/apps/image-viewer/*`

| Hạng mục | Trạng thái |
|---|---|
| Kiến trúc 6 crate, ranh giới `0%` GUI ở protocol/core/host/headless, `0%` decoder ở cli | ✅ Implemented & Verified (`check_deps.py`) |
| Zero-wait single-file open + `VolumeIoGate` + quét nền `0` eager `stat()` | ✅ Verified (strace, ma trận 4 ổ đĩa) |
| 3 chế độ decode: `SingleTexture` / `TiledLod` 512×512 / `StreamedOverview` `O(width)` | ✅ Verified (panorama 20000×3000, stream 16384×16384) |
| Đa định dạng: **21 nhóm / 61 đuôi / 48 MIME**; HEIC lazy `dlopen`, AVIF/JXL/SVG/PSD/RAW | ✅ Verified |
| Container `.cbz` / `.zip` / `.pdf` qua `VirtualEntryRef` | ✅ Verified |
| Filmstrip ảo hoá `O(visible)`, mặc định OFF, huỷ VRAM khi ẩn | ✅ Verified |
| Reader: `Single` / `Dual` (manga RTL–LTR, tách bìa) / `Vertical` (manhwa fit auto/width/original) | ✅ Verified |
| Color & Light (panel `A`: `Apply`/`Reset`, `save_edited_in_place`, nướng vào Export/Print) | ✅ Verified (`T2`/`T18` — đồng bộ preview & export) |
| Info + Inspector là hai panel độc lập, dock/floating | ✅ Verified |
| Quick Actions **32 mục** (`ViewerQuickActionId::ALL`) + `Spring` + `pinned` + `Print` + nhóm `ZoomGroup`/`ActionGroup`/`NavGroup`/`ViewModeGroup`; cỡ icon 20–256 pt | ✅ Verified (mặc định 24 pt) |
| Settings 5 tab (`DEFAULT_SETTINGS_WIDTH = 620.0 pt`), Tab `Plugins`, footer `Restore Default --- OK \| Cancel \| Apply` + staged draft | ✅ Verified (`T15`/`T19`/`T23`) |
| Quick Edit (`Q`): Transform / Crop / Resize + binder 2-trong-3 (`SizeBinding`) + 9 ratio preset + LoRA 1024/768 + Export 14 định dạng / PDF / Print CUPS | ✅ Verified (`verify_viewer_quick_edit_export.py` PASS; inQueue thật `[manual]`) |
| Plugin Engine khái quát + Standalone `plugins/ocr-translate` (`"apps": ["viewer"]`) | ✅ Verified (`verify_viewer_ocr_translate.py` + `plugins/ocr-translate/test_plugin.py` PASS; `render_plugin_panel_body`, `PluginExtensionCatalog`, `viewerctl plugin`, `--plugin`, `viewer_plugin_action`; `0%` OCR hardcode trong Viewer); Phase K/L/M(khó)/N **tạm ngưng** (`T6`) |
| Toolbar Placement (`Top` / `Bottom` / Floating `HUD` 6 anchor, `Always`/`AutoHide`, `Ctrl+Shift+T`, Info Chip, 0 idle repaint) | ✅ Verified (`T5` — `top_bar` + `settings_dialog` tests PASS) |
| Wayland `xdg_activation_v1` + `window_focus` hợp nhất tại L2 `comp-egui-kit` | ✅ Verified (`T4` — 3 app dùng chung) |
| Menu Options auto-close (`stay_open_ids: &[]`, `trailing_check: true`) | ✅ Đồng bộ 3 app (`T22`) |

### 1.2 Photon Manager — `crates/apps/image-manager/*`

| Hạng mục | Trạng thái |
|---|---|
| Refactor từ `image-browser` → `image-manager` (`manager-*`, `photon-image-manager*`) | ✅ Verified |
| 3 chế độ xem `Grid` / `List` / `Details`, `O(visible)` | ✅ Verified |
| Thumbnail cache QOI `.phth` trên đĩa (atomic, cắt trần) | ✅ Verified |
| Quick Access, Explorer từ `/`, filter `Ctrl+F`, reveal file | ✅ Verified |
| Preview / Info & Inspector (dock + floating resize đa cạnh) | ✅ Verified |
| Thao tác tệp: Copy/Paste/Copy To/Move To/Rename/Duplicate/Trash/Delete | ✅ Verified |
| Settings + Tab `Plugins` + staged draft + Companion Apps + Quick Actions `Pin`/`Spring` + Options popover auto-close | ✅ Verified (`T19`/`T22`/`T23`) |
| Batch & Plugins (nền pipeline) | ⏸ Tạm ngưng theo yêu cầu (2026-12-01, `T8`) |

### 1.3 Photon Editor — `crates/apps/image-editor/*`

| Hạng mục | Trạng thái |
|---|---|
| Phase 9A–9E: đa tài liệu dạng tab (Rename Tab/File, Tab & Empty-Strip context menu, Close Others / Close to Right / Close All, Copy Path) | ✅ Verified |
| `256×256` sparse CoW `TiledSurface` / `TiledMask`; layer trống trên 16K×16K = **0 tile** | ✅ Verified |
| 7 chế độ hoà trộn W3C Straight-RGBA8 | ✅ Verified (pixel-exact) |
| Masked Layer chuẩn Photoshop (Reveal/Hide All & Selection, Focus `Pixels`/`Mask`, Link/Unlink, Apply, Invert, Transfer CoW, Solo/Rubylith, Clipping chain, `Ctrl+Click` Layer/Mask thumb) | ✅ Verified (2026-12-03) |
| Menu chuột phải 3 ngữ cảnh trên Layers Panel (`Layer` + plugin, `Mask`, `Background`), Top Bar `Layer > New ▸ / Layer Mask ▸ / Arrange ▸`, `New Layer…` (`Ctrl+Shift+N`), `F2` Rename Layer | ✅ Verified (2026-12-03) |
| Undo/Redo `TilePixelDelta` + `gesture_id` | ✅ Verified |
| `CompositorWorker` + `CpuCompositeCache` + `TileMipCache` (`pyramid.rs`) + 3-Tier Projection Cache + `stale`-until-ready GPU tiles 512×512, `rayon` parallel, `0` idle upload | ✅ Verified (P1+P2+P3 — 2026-12-03) |
| `.ora` round-trip đầy đủ, `.psd` layer-stack import | ✅ Verified |
| Save / Save As / Export an toàn (`.tmp` + `.bak`, chặn silent flatten & ghi đè nguồn) | ✅ Verified |
| Clipboard: Copy Layer / Copy Merged / Cut / Paste / Paste in Place / Paste Into + context menu + `Paste Options` | ✅ Verified |
| Panel nhiều tab (`Layers` / `History` / `<Tool> Options`), Seamless IDE Dock | ✅ Verified |
| Layer đa loại (`Paint` / `Vector` / `Text` / `Adjustment`) + `.ora` round-trip (`photon:text`, `photon:adjustment`, `photon:vector`) + popover `+ New Layer` ở thanh đáy Layers + full-row selection | ✅ Implemented & Verified (2026-12-04) |
| Công cụ hoạt động đầy đủ | **`Move` · `Hand` · `Zoom` · `SelectRect/Ellipse/Lasso/Poly/Magnetic/MagicWand` · `Crop` · `Brush` · `Eraser` · `Gradient` · `Eyedropper` · `Pen` · `PathSelect` · `Text` · `Shape`** + **`Free Transform (Ctrl+T)`** | ✅ Verified (2026-12-04) |
| Vector Shape & Path Editing | Auto-naming (`Rectangle 1`, `Star 1`…), `Add to Layer` / `New Layer`, 8 handle resize, smart handles (`Corner Radius`, `Star Inner`, `Polygon Radius+Rotate`, `Line Endpoints`), Bézier anchor/handle drag, `Shift+Click` add anchor, `Alt+Click` Corner↔Smooth, `Convert to Path`, Live Shape Properties Inspector | ✅ Verified (2026-12-04) |
| Adjustments, Auto Tone & Filters (menu `Filter`) | `Auto Tone/Contrast/Color`, 12 Adjustments (gồm `Curves` spline+histogram, `Levels`), 10 Spatial Filters (`Gaussian/Box/Motion Blur`, `Unsharp Mask`, `Sharpen`, `High Pass`, `Add Noise`, `Median`, `Mosaic`, `Vignette`), modal Rule #15–#16 (`transparent_backdrop` + `Live Preview` + giữ viền Selection) | ✅ Verified (2026-12-04) |
| Align / Distribute / Numeric Position | 6 phép Align, 2 phép Distribute, nhập tọa độ X/Y | ✅ Verified (2026-12-04) |
| Object Select + multi-object Align/Distribute | `A`/`Shift+A` flyout; `Move (V)` layer-only; marquee, group bbox, batch delete/nudge; object align/distribute commands + CLI; [`docs/plans/editor-object-select-multiple-align-plan.md`](plans/editor-object-select-multiple-align-plan.md) | ✅ Implemented & Verified (2026-12-04, visual GUI) |
| Kế hoạch UX Editor (Shape flyout/Object vs Node Select/Dynamic Tabbed Dock) | `Shift+U` + flyout 5 loại shape; `V` = Object Select, `A` = Node Select (shared helpers); dock 4 tab độc lập, `+` có điều kiện, context menu + `Float Tab`, kéo-thả tab (Insert/Split), `Properties` context-sensitive (Vector/Text/Adjustment/layer info), migration `ui_state.json` — [`docs/plans/editor-tools-select-and-dock-plan.md`](plans/editor-tools-select-and-dock-plan.md) | ✅ Implemented & Verified (2026-12-04, visual screenshots) |

---

## 2. Trạng thái theo tầng nền tảng

| Hạng mục | Trạng thái |
|---|---|
| **L1** `fw-*` (9 crate): protocol, storage, runtime, observe, ipc, cli, mcp, shell, automation | ✅ Verified, `0%` GUI/decoder/L2/L3 |
| **L2** `comp-*` (5 crate): image, dir-scan, open, egui-viewport, egui-kit | ✅ Verified |
| Cô lập `(app_id, profile, instance)`; Prod + Dev chạy song song | ✅ Verified |
| IPC unix socket (Windows named pipe **chưa** — nợ T10), giới hạn khung NDJSON 1 MiB, socket `0o600` | ✅ (Linux) / ❌ (Windows) |
| Journal JSONL + replay `0 divergence` | ✅ Verified |
| Scenario engine `fw-automation` (6 loại bước) | ✅ Verified |
| Unified Code Mode MCP (`fw-mcp` → `photon-mcp`, JSON-RPC 2.0 stdio `2024-11-05`, 3 tools: `photon_search`, `photon_execute` sandbox Rhai, `photon_screenshot`, tự khám phá instance & nhận diện serde tag) | ✅ Verified (`verify_e2e_and_bench.py` Scenario C PASS + `fw-mcp`/`fw-shell` unit tests PASS + `check_deps.py` PASS) |
| DPI chống double-scaling (GNOME/KDE/Windows) | ✅ Verified KDE Wayland 1.25×, X11 Xwayland, GNOME sim `GDK_SCALE=2` |
| Font: chỉ nhúng `NotoSans-Regular.ttf`, `0` lượt mở font hệ thống | ✅ Verified (strace) |
| L1 Child Process Supervisor + flow control | ⏸ Tạm ngưng theo yêu cầu (2026-12-01, `T9`) |
| Windows `*-{host,gui,headless}` | ⏸ Tạm ngưng theo yêu cầu (2026-12-01, `T10`) |

---

## 3. Giới hạn đã ghi nhận (trung thực)

1. **Môi trường đã kiểm chứng**: KDE Plasma Wayland (`1.25×`), X11 qua Xwayland (`1.25×`, 3 app),
   GNOME X11/Wayland **mô phỏng** (`GDK_SCALE=2`). **GNOME Shell thật**, **Windows 10/11 native GUI**
   (`T10`/`T11` tạm ngưng) và **macOS** chưa chạy trực tiếp.
2. **CI Windows** chỉ `cargo check`/`cargo test` 9 crate `*-{protocol,core,cli}`; `*-{host,gui,headless}`
   chờ transport `not(unix)` của `fw-ipc::server`.
3. **Script verify GUI (`T12`)**: đã bổ sung `scripts/verify_window_guard.py` (`debug resize` + `[manual]` skip nếu WM cố định/ép cửa sổ < `1024×680` trên VM) trên 9 script GUI.
4. **`verify_phase4_open_and_formats.py`** cần binary `magick` (ImageMagick; đã có trong `.github/workflows/ci.yml`).
5. **Định dạng nén khối vượt `ram_budget_mib`** (WebP/AVIF/JXL/EXR) trả lỗi có cấu trúc
   `RamBudgetExceeded` thay vì âm thầm downscale.
6. **Color & Light** nay đồng bộ với Export/Print và lưu nguyên tử qua `Apply` (`save_edited_in_place` + `.bak`).
7. **Editor** đã kích hoạt `Move`, `Hand`, `Zoom` cùng bộ công cụ vùng chọn (`Marquee`, `Lasso`, `Magic Wand`) ở `HEAD`; bản working tree bổ sung `Crop`, `Brush`, `Eraser`, `Eyedropper`, `ResizeImage` (cần chạy lại `just check` + `verify_phase9_editor.py`); chỉ `Gradient`, `Text`, `Shape` còn vô hiệu (`T7`) và OCR Phase K–N (`T6`) đang tạm ngưng.
8. **Thao tác OS/WM/CUPS thật** (Save-As dialog, máy in CUPS thật, resize thủ công dưới `min_inner_size`, đổi theme OS) vẫn giữ nhãn `[manual]`.

---

## 4. Tài liệu liên quan

| Tệp | Nội dung |
|---|---|
| [`plans/technical-debt-and-remaining-work.md`](plans/technical-debt-and-remaining-work.md) | Backlog T1–T23 (trạng thái hoàn tất & tạm ngưng) |
| [`plans/editor-transform-plan.md`](plans/editor-transform-plan.md) · [`plans/editor-layer-types-plan.md`](plans/editor-layer-types-plan.md) · [`plans/editor-shape-curve-tools-plan.md`](plans/editor-shape-curve-tools-plan.md) · [`plans/editor-align-and-position-plan.md`](plans/editor-align-and-position-plan.md) · [`plans/editor-filters-and-adjustments-plan.md`](plans/editor-filters-and-adjustments-plan.md) | Kế hoạch Editor (Transform, Layer Types, Shape/Curve, Align/Position, Filter/Adjustments) |
| [`HANDOFF.md`](HANDOFF.md) | Trạng thái phiên làm việc & việc đang dở |
| [`TEST-REPORT.md`](TEST-REPORT.md) | Số liệu kiểm thử & benchmark |
| [`WALKTHROUGH.md`](WALKTHROUGH.md) | Nhật ký theo phase (phase cũ ở `archive/`) |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) · [`CLI.md`](CLI.md) · [`CONFIG.md`](CONFIG.md) · [`COMPONENTS.md`](COMPONENTS.md) | Tham chiếu kỹ thuật |
