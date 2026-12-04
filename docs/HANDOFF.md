# Development Handoff — `photon` (Photon Image Suite)

> **Điểm đồng bộ trạng thái giữa các phiên làm việc cho mọi coding agent** (OpenCode, Codex,
> Antigravity, …). Chỉ cập nhật khi trạng thái / quyết định / việc đang dở thay đổi.
> Luật phát triển: [`../AGENTS.md`](../AGENTS.md) · Hướng dẫn dev: [`../README.dev.md`](../README.dev.md).

---

## 1. Trạng thái & Git

| Mục | Giá trị (2026-12-04) |
|---|---|
| Repository | `/mnt/sdd-data/Projects/photon` (symlink `~/Projects/photon`), `origin = git@github.com:tienv2i/photon` |
| Nhánh làm việc | `main` |
| Phiên bản | `1.0.0-beta.1` · Rust edition 2024 · Toolchain `1.100.0` (MSRV 1.95) · resolver 2 |
| Nhánh khác | `origin/feat/viewer-plugin-engine` (`179af1b`, đã gộp vào `main`), `legacy` (`8422969`, mã `iced`/`wgpu` cũ), `wip-legacy` (`db98bf6`, dirty edits cũ) |
| L1/L2 | **in-repo** `crates/framework/*` + `crates/components/*`, nối bằng `path =`. `Cargo.lock` **không** tham chiếu `photon-framework` |
| Sibling repo | `~/Projects/photon-framework` tồn tại song song nhưng **không** được `photon` dùng; `.cargo/config.toml` của repo này chỉ cấu hình `clang` + `lld` |
| Lịch sử commit | Commit gần đây: object commands/CLI, Object Select + multi-select + align UI, docs/E2E. Trước đó 5 commit: shape rail flyout + 5 icon, tách Object/Node Select, dynamic tabbed right dock + context menu, tab drag-and-drop, audit-fix (`+` có điều kiện, `Float Tab`, `Properties` context-sensitive). Xem `git log -5`. Bộ tính năng Editor lớn (`Text Layer`, `Adjustment Layer`, `Vector/Shape/Pen/PathSelect` + on-canvas handles + `Convert to Path`, `Free Transform`, `Auto Tone/Contrast/Color`, 12 `Adjustments` + `Curves` spline/histogram, 10 `Filters` với Live Preview modal Rule #15–#16, `Align/Distribute`, 25 SVG icon mới + `selectable_labels = false` ở `comp-egui-kit`, sửa full-row Layers + popover `+ New Layer` + sửa cursor menu & giữ viền Selection khi preview) + kế hoạch UX tiếp theo [`docs/plans/editor-tools-select-and-dock-plan.md`](plans/editor-tools-select-and-dock-plan.md) |

---

## 2. Việc đã hoàn thành (mốc gần nhất — 2026-12-04, `1.0.0-beta.1`)

- **Release `v1.0.0-beta.1`, Linux Packaging (`.deb`, `.rpm`, Arch `.pkg.tar.zst`, `.AppImage`, `.flatpak`), Pre-Beta UX Fixes & Refreshed READMEs (`main`)**:
  - **`Filter → Levels…` (`Ctrl+L`)**: Đưa `Levels…` trực tiếp ra menu `Filter` kèm phím tắt `Ctrl+L`; nâng cấp dialog `Levels` với Histogram tương tác, 3 chốt kéo Input (Black/Gamma/White), thanh kéo Output gradient (Black/White), cùng nút `Auto` (0.5% clip theo kênh) & `Reset`.
  - **Top-Down `Select (V)` & Clean Bounding Box**: Sửa `vector_transform_overlay.rs` + `canvas_stage.rs` để `Select (V)` luôn chọn đối tượng từ layer trên cùng xuống dưới (kể cả khi layer dưới đang được chọn), tôn trọng trạng thái ẩn/khoá của Group cha; ẩn toàn bộ node/path wireframe khỏi `Select (V)` (chỉ hiện trong `PathSelect (Shift+P)`), vẽ khung bounding box hợp nhất sạch sẽ cho Raster/Text/Vector đơn hoặc đa đối tượng, và sửa `marquee_rect` sang toạ độ màn hình (`doc_to_screen`).
  - **Shared Paper & Display Size Presets (`comp-egui-kit`)**: Thêm `PAPER_PRESETS` (300 DPI: `A4`, `A4 Landscape`, `A3`, `A5`, `A6`, `B5`, `US Letter`, `US Legal`, `US Tabloid`, `Photo 4×6"`, `Photo 5×7"`) và `STANDARD_SIZE_PRESETS` dùng chung cho Viewer (`Quick Edit Resize`), Manager (`Batch Resize`), và Editor (`New Document` kèm `Clipboard`, `Image Size`).
  - **Linux Packaging & Release CI**: Thêm `packaging/linux/{nfpm.yaml,io.github.tienv2i.Photon.metainfo.xml,appimage/AppRun,flatpak/io.github.tienv2i.Photon.yml}`, `scripts/package_linux.py`, recipe `just package-linux`, và workflow `.github/workflows/release.yml` tự động build & phát hành `.deb`, `.rpm`, `.pkg.tar.zst`, `.AppImage`, `.flatpak`, `.tar.gz`, `SHA256SUMS.txt` trên tag `v*`.
  - **Docs**: Viết lại `README.md` (chuẩn người dùng cuối với hướng dẫn cài đặt 5 định dạng Linux) và `README.dev.md` (dành riêng cho lập trình viên).

- **Editor 1.0-beta Readiness — 3×3 Bicubic Bézier Mesh Warp, Layer Group, Blend-If, Smart Distance Guides, Pen Snap/Flatten & Path Properties (`main`)**:
  - **3×3 Bicubic Bézier Mesh `Warp`** (`editor-protocol`, `editor-core/src/transform.rs`, `editor-gui`): Thêm `TransformSpec::MeshWarp { src_rect, grid: [[f64; 2]; 16] }`, bộ giải Newton-Raphson với 9×9 seed + 7 preset (`Custom`, `Arc`, `Arch`, `Bulge`, `Flag`, `Wave`, `Fish`) + `Bend`, lưới 4×4 kéo 16 điểm trực tiếp trên canvas, live GPU preview `12×12`, nối vào Tool Rail Transform flyout và `Edit > Transform > Warp (Mesh)`.
  - **Layer Group (`LayerKind::Group`, `Ctrl+G`)**: Thêm `parent_id`, `group_expanded`, `AddLayerGroup`, `SetLayerParent` (chống vòng lặp), `SetGroupExpanded`, kế thừa visibility khi compositing trong `blend.rs`, cây thư mục thụt lề + chevron đóng/mở trong Layers panel, và mục `Layer Group` trong `Layer > New ▸` & `+` Layers.
  - **Pen/Bézier & Path hoàn thiện**: Snap điểm cuối + vòng tròn đóng path + double-click tự đóng & commit; `[`/`]` tăng/giảm Border Size + live preview độ dày/màu viền + ô chọn màu Fill/Border ngay lúc vẽ; tự flatten lên Layer thường (`LayerKind::Raster`) khi không bật `New Layer`; bổ sung **Path Properties** (`Nodes`, `Closed`, `Fill Rule`, `Reverse`/`Simplify`/`Stroke → Path`), `PathNodeOp::DeleteSegment`, và **Scale/Rotate nhóm node** trong `PathSelect`.
  - **Blend-If & Smart Distance Guides**: Nối pixel-level Rec.709 luminance gating cho `LayerProperties::blend_if` + `fill_opacity` + thanh màu `color_tag` trong Layers; thêm Figma-style Smart Distance Guides (`XX px`) khi kéo trong `ObjectSelect` & `Transform`.
  - **Kiểm chứng**: `just check` **4/4 PASS** (gồm unit test mới cho `MeshWarp`, `LayerGroup`, `Blend-If`, `DeleteSegment`), `just build editor --with-headless` **PASS**, `verify_phase9_editor.py` **PASS 3/3** (`idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`, `open_4k_ms = 37.41 ms`, `16k_sparse_50 = 17.98 MiB` RSS). Toàn bộ 7 file `docs/plans/editor-*-plan.md` đã đạt ✅ hoàn tất.

- **Editor All Filters Sync, Plugin Panels (`Tools` menu), Layer Properties, Snap/Smart Guides, Path Node Ops & UX Polish (`main`)**:
  - **All Filters Dialog & Permanent Sync Rule**: Thêm `ALL_FILTER_CATALOG` (`filter_dialogs.rs`, đủ 12 Adjustments + 10 Spatial Filters) kèm dropdown `Filter` ở đầu modal Adjustments/Filters (hỗ trợ chuyển qua lại trực tiếp với Live Preview Rule #15–#16), `Filter > All Filters…`, `Layer > New Adjustment Layer > All Adjustments…` + đủ 12 loại, và lưu quy tắc đồng bộ vĩnh viễn tại `crates/apps/image-editor/AGENTS.md`.
  - **Per-Layer `LayerProperties` (`editor-protocol`, `editor-core`, `editor-gui`)**: Thêm `LayerProperties` tùy chọn (`Option<LayerProperties>`: `fill_opacity`, `color_tag`, `blend_if_enabled` + `blend_if_this_range` / `blend_if_underlying_range`, `custom: BTreeMap<String, String>`) và lệnh `SetLayerProperties` có gesture coalescing + Undo/Redo, chỉnh trực tiếp trong tab `Properties` (cùng Effect switcher cho Adjustment Layer).
  - **Additional Panels & Editor Plugin System (`Tools` menu)**: Thêm panel `Color` và `Adjustments` vào `RIGHT_DOCK_PANEL_IDS`, thêm menu **`Tools`** (truy cập nhanh `All Filters`, `Liquify`, toàn bộ panel plugin động đăng ký cho `"editor"` như `dewatermark_editor_panel`, `rembg_editor_panel`, và `Manage Plugins…`), render thân panel plugin qua L2 `comp_egui_kit::render_plugin_panel_body` + L1 `AppPluginBridge::save_param_value` / `invoke_action_with_params`.
  - **Snap & Smart Guides mở rộng**: Bổ sung thu thập biên & tâm từng **Vector Object** (`collect_object_axis_targets`) + `compute_rect_snap_f32` / `compute_point_snap_f32`, nối live Smart Guides cho **Transform** (`Move`, `Pivot`), **ObjectSelect** (`Move`), và **PathSelect** (kéo node snap theo biên/tâm canvas, guides, layer, object và các node cùng path; giữ `Alt` tạm tắt snap).
  - **7 Thao tác Node cho PathSelect (`PathNodeOp` + `EditVectorPathNodes`)**: `Delete` (`Del`/`Backspace`), `AddMidpoint` (De Casteljau cho Cubic), `ToCorner` (bẻ góc), `ToSmooth` (bo mượt Catmull-Rom), `RoundCorner { radius_px }` (bo góc tròn kappa `0.5522848`), `Join` (nối 2 node / gộp 2 path hở hoặc đóng 1 path hở), `Break` (mở path đóng hoặc tách path hở thành 2 item), nối đủ vào Tool Options của `PathSelect` và menu `Path`.
  - **History `Original`, Quick Actions (`Snap`, `Reset`), & Transform `X/Y/W/H/Ratio`**: Hiển thị rõ mốc **`Original`** (kèm nút `Reset to Original` trên thanh công cụ History), thêm `ResetDocument` (`Reset`) cùng `ToggleSnap` (`Snap`) vào Quick Actions mặc định & pinned, và chuẩn hoá bảng Transform dùng đúng cụm `X / Y` (`px`) + L2 `width_height_ratio` (`SizeBinding`) + `Preset` đồng bộ với panel Crop.
  - **Kiểm chứng**: `just check` **4/4 PASS** (gồm unit test mới cho `ALL_FILTER_CATALOG`, `SetLayerProperties`, và toàn bộ 7 `PathNodeOp`), `just build editor --with-headless` **PASS**, `verify_phase9_editor.py` **PASS 3/3** (`idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`, `open_4k_ms = 39.32 ms`, `journal_divergences = 0`), `verify_editor_object_select.py` **PASS**, và đã kiểm chứng thị giác trực tiếp trên screenshot OpenGL (`artifacts/verified_phase9_editor_workspace.png`). Thao tác kéo chuột thật trên WM vẫn là `[manual]`.

- **Editor Transform Fix, Align Panel, Fill/Gradient, Path Booleans & Liquify (`main`)**:
  - **Transform & Selection**: Chặn xung đột input giữa Transform và công cụ nền (Selection/Marquee/Move/Brush), thêm live cutout backdrop (khoét bỏ pixel vùng chọn/layer cũ khỏi canvas khi kéo preview, `0` idle GPU uploads), chiếu trực tiếp Marching Ants theo `CompiledTransform::forward`, lưới `12×12` projective cho `Distort`/`Perspective`, sửa toán học neo góc/cạnh đối diện theo góc xoay, bảo toàn quad khi kéo Pivot, tách riêng panel cho từng mode Transform (`Scale`/`Rotate`/`Skew`/`Distort`/`Perspective`/`Free Transform`), và bổ sung hỗ trợ `LayerContent::Text` ở `editor-core`.
  - **Sidebar Tab Row-to-Row & Layers Fix**: Cho phép thả tab vào row đang thu gọn (`collapsed`), sửa `top_split_strip`/`bottom_split_strip`, lọc bỏ group floating trong `Move Up`/`Move Down`, sửa lỗi giãn ngang khung Layers khi expand Vector Layer (`render_vector_child_rows`).
  - **Align Panel độc lập (`align`)**: Thêm tab `Align` vào `RIGHT_DOCK_PANEL_IDS` (mặc định nằm cùng `Layers` ở hàng 2) + `Window > Align`, tự động canh lề / dãn đều cho cả object đang chọn lẫn layer.
  - **Fill (`PaintBucket`) & Gradient (học theo `origin/legacy`)**: Thêm `fill_gradient.rs` (`FloodFill` contiguous/global/sample-all/tolerance/blend/selection/mask + `DrawGradient` 6 hình học `Linear`/`Bilinear`/`Radial`/`Square`/`Conical`/`Spiral`, 3 kiểu lặp, Bayer 4×4 dithering, multi-stop ramp), thanh ramp tương tác + 8 preset + kéo tay nắm Start/End live trên canvas (`G`).
  - **Menu `Path` & Boolean / Blend + Liquify (`Shift+X`)**: Thêm `path_ops.rs` (`Union`, `Subtract`, `Intersect`, `Exclude`, `Divide`, `Object to Path`, `Stroke to Path`, `Blend Paths`, `Reverse Path`, `Simplify Path`, `Path to Selection`, `Stroke Path with Brush`) + menu top-bar `Path`; thêm `liquify.rs` (6 chế độ từ `origin/legacy`: `Push`, `Bloat`, `Pucker`, `TwirlCw`, `TwirlCcw`, `Reconstruct` + baseline snapshot + `gesture_id` Undo + `[`/`]` chỉnh bán kính).
  - **Kiểm chứng**: `just check` **4/4 PASS**, `just build editor --with-headless` **PASS**, `verify_phase9_editor.py` **PASS 3/3** (`idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`, `journal_divergences = 0`, `16k_sparse_50 = 18.13 MiB`, `gui_frame_ready_ms = 41.64 ms`), `verify_editor_object_select.py` **PASS**, và đã kiểm chứng thị giác trực tiếp trên screenshot OpenGL (`artifacts/verified_phase9_editor_workspace.png`). Kéo chuột thật trên WM vẫn là `[manual]`.

- **Object-First Select / Vector child layers**: tool `Select (V)` là default và nút đầu tiên; Move tool bị loại khỏi rail (giữ legacy alias). Selection cross-layer qua `EditorObjectRef`, drag/nudge/align/delete theo target, vector child rows trong Layers panel, raster/text alpha hit-test, Adjustment panel-only. Shape/Pen commit resolve theo target layer với atomic undo. Transform group có live preview image-follows-quad. Ghi chú phase kế tiếp tại `docs/plans/editor-next-phase-notes.md`.

- **Path Select và sidebar hai hàng**. `Shift+P` chọn anchor và tay nắm Bézier xuyên các Vector Layer. Chỉnh node trên shape chuyển hình học sang path trong cùng bước Undo. Sidebar hỗ trợ đổi chỗ từng tab, chuyển hàng và tách nhóm ở mép hàng.
- Kiểm chứng đợt này đã qua `just check`, build dev Editor với headless và `verify_phase9_editor.py`. Trên cửa sổ sandbox, `ui-tree` xác nhận hai hàng sidebar, Select All Nodes và Deselect Nodes. Đã xem screenshot Dark và Light. Test egui kiểm tra thả tab vào hàng khác và vào mép để tách nhóm. Kéo node và tab bằng chuột thật vẫn là kiểm chứng `[manual]`.


### Các mốc trước trên `0.1.8-dev`

- **Editor UX Plan — Shape flyout · Object/Node Select · Dynamic Tabbed Dock (4 commit, `main`)**:
  - `comp-egui-kit`: 5 icon shape (`ShapeRect/Ellipse/Polygon/Star/Line`) + `DockTabGroup`/`TabbedSidebarDockState` + `TabDragPayload`/`SidebarTabDrop`; tab bar tự rút gọn nhãn, ghost badge, vạch chèn dọc/vạch tách ngang; helper dùng chung (`active_vector_layer_items`, `hit_test_item_body`, `vector_object_hit_test`, …) không nhân bản logic giữa Object/Node Select.
  - `editor-gui`: rail `Shape` flyout + `Shift+U`, `Move (V)` object vs `Node Select (A)`, right dock 4 panel (`Tool Options`/`Properties`/`History`/`Layers`), `+`, context menu tab, kéo-thả gộp/đổi thứ tự/tách nhóm, migration state và menu `Window`.
  - Audit-fix (sau đối chiếu plan): `+` chỉ hiện khi còn panel đóng; `Float Tab` tách đúng tab thành group nổi; `Properties` context-sensitive cho Vector/Text/Adjustment/Raster/Group; `split_tab_to_new_group` cho phép tab đơn khi đổi slot.
  - Kiểm chứng: `just check` **PASS**, `just build editor --with-headless` **PASS**, `python3 scripts/verify_phase9_editor.py` **PASS** (`idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`), `clippy -D warnings` + unit tests L2/Editor PASS. Kiểm chứng thị giác tự động: 6 screenshot `artifacts/visual_editor_*.png` + OCR/pixel-diff xác nhận `+` chỉ xuất hiện khi đóng tab, `Properties` đổi theo layer. Chưa kiểm chứng tay trên WM: kéo/thả chuột thật, shape flyout (`[manual]`).

- **Photon Editor — Bộ công cụ Vector/Text/Adjustment/Filters/Transform/Align & UI Polish (working tree, `0.1.8-dev`)**:
  - **Core & Protocol (`editor-protocol`, `editor-core`, `editor-cli`)**:
    - Thêm `filters.rs` (histogram, Auto Tone/Contrast/Color, Fritsch-Carlson monotonic spline Curves, Levels, 12 Adjustments, 10 deterministic zero-seam Spatial Filters, Selection feather blend, Mask target), `text.rs` (`TextLayerData` + `ttf-parser` outline rasterizer + `.ora` round-trip), `vector.rs` (`geometry_to_bezier_path`, `vector_item_bounds_local`), `transform.rs` (Free Transform affine/perspective), và `LayerContent::Adjustment` (0 tile RAM, mask + clipping + LOD + 3-Tier Projection Cache).
    - Nối đủ CLI `add-text-layer`, `add-adjustment-layer`, `auto`, `adjust`, `filter`, `align`, `distribute`; mở khoá `EditorTool::{Text, Shape, Pen, PathSelect, Gradient}` + auto-naming (`Rectangle 1`, `Star 1`…) + `AddVectorItem.force_new_layer`.
  - **GUI & L2 (`comp-egui-kit`, `editor-gui`)**:
    - Thêm 25 icon SVG `24×24` trong `comp-egui-kit/src/icons.rs`, bật `style.interaction.selectable_labels = false` ở `theme.rs` & `widgets.rs`.
    - Thêm `filter_dialogs.rs` (modal Adjustments/Filters theo Rule #15–#16: `transparent_backdrop: true`, `auto_fit_height: true`, `[Live Preview] --- [Apply | Cancel]`, đồ thị Curves 256×256 + Histogram, giữ viền Selection marching ants trên lớp preview).
    - Chuyển `Adjustments` & `Auto` sang menu `Filter`; sửa Layers panel (chọn full-row, thanh công cụ đáy chia đều, nút `+` popover chọn loại layer); hoàn thiện `vector_transform_overlay.rs` (8 resize handles, smart handles cho Rect/Star/Polygon/Line, Bézier anchor/handle drag, `Shift+Click` add anchor, `Alt+Click` Corner↔Smooth, `Convert to Path`, Live Shape Properties Inspector); sửa lỗi ghi đè cursor trên dropdown menu.
  - **Planning**: Lập kế hoạch UX đợt tiếp theo tại [`docs/plans/editor-tools-select-and-dock-plan.md`](plans/editor-tools-select-and-dock-plan.md) (Shape Tool Rail flyout + 5 SVG icon, phân vai `Move/Object Select (V)` vs `Node Select (A)`, và Dynamic Tabbed Sidebar `DockTabGroup`).
  - **Kiểm chứng**: `just check` **4/4 PASS** + `verify_phase9_editor.py` **PASS** (`16k_sparse_50` = `17.84 MiB` RSS, `0` idle GPU uploads, `0` pan/zoom recomposites, `gui_frame_ready_ms = 44.05 ms`); sau đợt chỉnh sửa vector handles/cursor/selection đã PASS `fmt --check`, `check_deps.py`, `clippy -D warnings`, `editor-core` & `editor-gui` tests.
- **Chuyển đổi sạch sang Unified Code Mode MCP (`photon-mcp`, sandbox Rhai, `HEAD` `1d380d4`)**:
  - **L1 (`fw-storage`, `fw-shell`, `fw-mcp`)**: Mở `fw_storage::{runtime_home, data_home}`; thêm `fw_shell::discover_live_instances` (quét `instance.json` cho `prod`/`dev`/`sandbox`, tự dọn socket chết); tạo crate mới [`crates/framework/fw-mcp`](../crates/framework/fw-mcp/Cargo.toml) (`photon-mcp`, `0%` GUI/decoder/L2/L3) với 3 tools cố định (`photon_search`, `photon_execute` dùng `rhai` sandbox `max_operations=50_000` không I/O file/mạng, `photon_screenshot` trả PNG base64) và tự nhận diện serde tag (`"type"` cho Viewer, `"op"`/`"query"` cho Manager/Editor/app mới).
  - **L3 & Build/Scaffold**: Gỡ sạch ~950 dòng MCP legacy trùng lặp khỏi `viewer-cli`, `manager-cli`, `editor-cli`; nối `photon-mcp` / `photon-mcp-dev` vào `justfile` (`just build-mcp`), `scripts/app.py` (`build`, `install`, `install-dev`, `cmd_new_app` thêm `JsonSchema` + `AppQuery::Schema`) và `scripts/check_deps.py` (cấm `rhai` ở `*-cli`, cấm GUI/decoder/L2/L3 ở `fw-mcp`).
  - **Kiểm chứng & Docs**: `python3 scripts/check_deps.py` PASS, `cargo fmt --all -- --check` PASS, `cargo clippy -D warnings` + `cargo test` các crate chạm (`fw-storage`, `fw-shell`, `fw-cli`, `fw-mcp`, `viewer-cli`, `manager-cli`, `editor-cli`) PASS, `just build viewer --with-headless && python3 scripts/verify_e2e_and_bench.py` PASS (`scenario_a_c_gui_and_mcp` `mcp_responses_verified=5`, `replay_divergences=0`); đồng bộ `README.md`, `README.dev.md`, `docs/{CLI,ARCHITECTURE,STATE,HANDOFF}.md`, `crates/apps/image-editor/AGENTS.md`.
- **Đang dở ở working tree (2026-12-03, chưa chạy lại full workspace `just check`)**:
  - **Photon Editor**: Mở khoá `Crop` (`C`), `Brush` (`B`), `Eraser` (`E`, [`brush.rs`](../crates/apps/image-editor/core/src/brush.rs)), `Eyedropper` (`I`), `ResizeImage` (`Ctrl+Alt+I`), mở rộng `ResizeCanvas` (`anchor_x`/`anchor_y`/`background`), `SetCanvasBackground`, CLI `crop-canvas`/`resize-canvas`/`resize-image`/`brush-stroke`, và nâng cấp `comp-egui-kit::SizeBinding` (`can_toggle`, `set_blank`, `set_pixels_preserving_ratio`).
  - **Planning, Rules & Docs**: Thêm bộ kế hoạch tại `docs/plans/` ([`editor-transform-plan.md`](plans/editor-transform-plan.md), [`editor-layer-types-plan.md`](plans/editor-layer-types-plan.md), [`editor-shape-curve-tools-plan.md`](plans/editor-shape-curve-tools-plan.md), [`editor-align-and-position-plan.md`](plans/editor-align-and-position-plan.md), [`editor-filters-and-adjustments-plan.md`](plans/editor-filters-and-adjustments-plan.md)); bổ sung Luật UI #15–#16 (`auto_fit_height`, modal tinh chỉnh Editor `transparent_backdrop: true` + `Live Preview` trái cùng hàng `Apply | Cancel` + tương tác `Selection`/`Layer`) và đồng bộ `README.md`, `README.dev.md`, `docs/{WALKTHROUGH,STATE,HANDOFF,CLI,ARCHITECTURE,COMPONENTS}.md`.
- **Photon Editor — Masked Layer chuẩn Photoshop, Layer/Tab Context Menus & Rename Tab/File/Layer (`HEAD` `2543976`)**:
  - **Protocol & Core (`editor-protocol`, `editor-core`, `editor-host`)**: Thêm `LayerMaskMode` (`RevealAll`/`HideAll`/`RevealSelection`/`HideSelection`), `LayerEditTarget` (`Pixels`/`Mask`), `AddLayerWithOptions`, `ApplyLayerMask` (CoW `TilePixelDelta` + xóa mask 1 bước Undo), `InvertLayerMask`, `SetLayerMaskLinked`, `MoveLayerMask` (gesture coalescing), `SetLayerEditTarget`, `LoadSelectionFromMask`, `TransferLayerMask` (0-byte `Arc::clone` copy & move), `SoloLayerVisibility`, `RenameDocument`, `RenameDocumentFile` (đổi tên tệp thực tế an toàn); `FillSelection`/`ClearSelectionPixels` hỗ trợ target `Mask`; `TiledMask::render_thumbnail` (`48×48` lazy) & `sample_canvas_preview_rgba` (Solo/Rubylith); chặn clip layer đáy (`cannot_clip_bottom_layer`).
  - **CLI (`editor-cli`)**: Nối đủ 12 lệnh mới (`add-mask --mode`, `add-layer-options`, `apply-mask`, `invert-mask`, `set-mask-linked`, `move-mask`, `set-edit-target`, `load-selection-from-layer/mask`, `transfer-mask`, `solo-visibility`, `rename-doc`, `rename-file`) + hỗ trợ tự động qua MCP `editor_dispatch`.
  - **GUI (`editor-gui`)**: Nâng cấp Layers Panel (`[Eye] [Layer Thumb] [Link] [Mask Thumb] [Name] [Lock]`, focus target, dấu `X` đỏ khi disable mask, thụt lề + gạch chân clip-base, `Shift+Click` range select, `Alt+Click` eye Solo / seam clipping / mask Solo, `Ctrl+Click` Layer/Mask thumb load selection, kéo-thả mask); 3 ngữ cảnh chuột phải (`Layer` + `PluginContextTarget::EditorLayer`, `Mask`, `Background`); Top Bar `Layer > New ▸` / `Layer Mask ▸` / `Arrange ▸` & `File > Rename Tab… / Rename File…`; modal `New Layer…` (`Ctrl+Shift+N`), `Rename Tab / File` & `Rename Layer` (`F2`, auto-focus); Tab Bar context menu (trên tab + vùng trống tab bar, `Close to the Right`, `Copy Path`, double-click đổi tên tab); Canvas Mask Solo / Rubylith (`\`) với `0` idle GPU uploads và Move Tool di chuyển riêng mask khi Unlinked.
  - **Kiểm chứng**: `just check` **PASS 4/4** (**54 suites / 361 passed / 0 failed**), `just build editor --with-headless` + `python3 scripts/verify_phase9_editor.py` **PASS 3/3** (`0` idle GPU uploads, `0` pan/zoom recomposites, `0` journal divergences, `open_4k_ms = 33.5 ms`).
- **Tối ưu Render & Live Preview Editor Canvas cho Ảnh Cỡ Lớn 8K–16K+ (P1 + P2 + P3)**:
  - **P1 (Lock-free & CPU 10×–20×)**: `DocumentRenderSnapshot` (nhả `doc_store.read()` trong `< 0.1 ms`, 0 pixel copy; UI thread đọc trước rồi mới `write()` khi có dirty tiles), `CancelToken` cooperative cancellation, tile-aligned scanline blitting (`blend.rs`, 0 `HashMap` lookup trong vòng lặp pixel + fast-path `Normal`), copy theo hàng trong `build_padded_gpu_tile_rgba_snapshot`, O(1) lazy-delete LRU cho cả `CpuCompositeCache` và `TiledViewportPool`, `mark_canvas_rect_stale` (giữ tile GPU cũ tới khi tile mới ghi đè in-place -> 0 flash), ưu tiên visible `TileJob` trước `OverviewJobKind::Subrect`, và time-budgeted GPU upload (`<= 3 ms` / tối đa `12` tiles/frame).
  - **P2 (Krita-style Instant Preview)**: `crates/apps/image-editor/core/src/pyramid.rs` (`TileMipCache` content-addressed lazy/incremental cho `TiledSurface` + `TiledMask`), LOD-native compositing (Overview 16K chỉ blend `<= 16` tiles tại `ov_lod` thay vì `4096`), song song hoá `rayon` cho mipmap + composite batch, và 2-phase interactive/idle scheduling trong `canvas_stage.rs`.
  - **P3 (Multi-Layer Projection Cache)**: 3-Tier Layer Stack Projection Cache (`Below` + `Active Clip-Group` + `Above` cho Normal layers) trong `CpuCompositeCache`.
  - **Kiểm chứng**: `just check` **PASS 4/4** (**54 suites / 316 tests passed / 0 failed**), `just build editor --with-headless` + `python3 scripts/verify_phase9_editor.py` **PASS** (`0` idle GPU uploads, `0` pan/zoom recomposites, `0` journal divergences, `open_4k_ms = 26.07 ms`).
- **Hoàn thiện plugin `plugins/dewatermark` (Gemini Reverse Alpha Blending) & `plugins/rembg` (Remove Background + Fill nền) + Viewer In-Place Backup/Reload**:
  - `plugins/dewatermark`: Port chuẩn thuật toán **Reverse Alpha Blending** (`assets/bg_48.png` + `assets/bg_96.png`, phát hiện đa tiêu chí + `Force Remove`), tách điều kiện hiển thị `Gemini` / `General`.
  - `plugins/rembg`: Thêm tuỳ chọn `Fill` (`Transparent` / `White` / `Black` / `Custom Color` kèm color picker cho `PluginParamKind::Color` ở `comp-egui-kit`).
  - L1/L3 (`fw-protocol` + `viewer-core`): Bổ sung `reload_active_file` và `auto_open_output` trong `PluginActionResult`; ở Viewer bỏ `New Layer`, chỉ giữ `Overwrite` (tự sao lưu `.bak`, ghi đè nguyên tử, tự reload canvas) và `Save Alongside` (tự mở file mới); sửa context menu Viewer sang `toggle_panel` + icon SVG (`eraser` / `sparkles`). Đã kiểm chứng thị giác trực tiếp trên ảnh Gemini thật & cửa sổ GUI Photon Viewer.
- **Chuyển hoá OCR & Translate thành Standalone Viewer Plugin (`plugins/ocr-translate/`)**: Xoá 100% hardcode OCR/Translate (`RegionOcrConfig`, `RegionToolKind`, `ViewerRegionOperation`, `region_panel.rs`, `region-ocr`, `viewer_region_job`) khỏi `viewer-*`. Bổ sung cơ chế plugin khái quát ở L1/L2 (`PluginParamCondition`, `options_from_models`, `swap_with`, `PluginSettingsHost::new_for_app`, `PluginExtensionCatalog`, `render_plugin_panel_body`) và CLI/headless/MCP (`viewerctl plugin`, `--plugin`, `viewer_plugin_action`, giữ nguyên 16 MCP tool). Standalone plugin `photon.ocr-translate` khai báo `"apps": ["viewer"]` nên chỉ nạp ở Viewer và bị cô lập ở Manager/Editor (`6/6` Python `unittest` passed).
- **Cổng workspace & Toolchain (`T14`)**: `just check` **PASS 4/4** (`check_deps.py`, `fmt --check`, `clippy -D warnings`, **54 suites / 299 tests passed**).
- **E2E & GUI verified trên bản `dev`**: `just build {viewer,manager,editor} --with-headless` PASS; `verify_viewer_ocr_translate.py`, `verify_e2e_and_bench.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase8_containers_and_streaming.py` PASS + live GUI screenshot `plugins/ocr-translate` verified.
- **L2 & Wayland Focus (`T4`, `T15`, `T20`)**: hợp nhất `window_focus::{WindowFocusHelper, launch_companion_app_with_activation}` (`xdg_activation_v1`) lên `comp-egui-kit`; sửa co giãn dialog + `SizeBinding` + `crop_xy_row`; promote `CommonUiPrefs`, `CommonAppearanceConfig`, `ThumbnailTexturePool`, `format_bytes`, `fw-storage` helpers.
- **Settings 3 app + Tab `Plugins` (`T19`, `T22`, `T23`)**: đồng bộ Controls 3 app, mở rộng `DEFAULT_SETTINGS_WIDTH = 620.0 pt` để 5 tab Settings không bị cắt, thêm Tab `Plugins` thống nhất (`PluginSettingsHost` + modal cài/gỡ/bật tắt/tải model AI), và thống nhất auto-close menu Options (`stay_open_ids: &[]`) trên cả 3 app.
- **Viewer (`T1–T3`, `T5`, `T16–T18`)**: nướng màu `Color & Light` qua `Apply`/`Export`/`Print`, dọn dead code `EditTool::Transform`, tái thiết kế `OCR & Translate` (`[Region | Pointer]`, 4 ComboBox, split box `Original`/`Translated`, danh sách `Translation Regions`), hoàn tất Toolbar HUD Phase 2 (`Top`/`Bottom`/`HUD` 6 anchor, `AutoHide`/`Always`, `Ctrl+Shift+T`, `HUD Info Chip`, `0` idle repaint), sửa phím tắt & Manhwa `Ctrl+Scroll` zoom.
- **Hạ tầng test & kiểm chứng (`T1`, `T12`)**: thêm `scripts/verify_window_guard.py` + `imagemagick` CI; chạy và PASS **9/9 script `verify_*.py`** trên bản `dev`.

---

## 3. Quyết định kiến trúc & bất biến

1. **Monorepo 3 tầng, một workspace**: L1/L2 nằm trong repo, nối bằng `path = "crates/framework/…"`.
   Giữ ranh giới `L3 → L2 → L1` một chiều để sau này tách `photon-framework` không phá vỡ gì.
   **Không** bật `[patch]` hay chuyển sang Git dependency trong lúc làm việc bình thường.
2. **Cô lập 6-crate mỗi app** (`protocol`, `core`, `host`, `headless`, `cli`, `gui`):
   - `*-{protocol,core,host,headless}`: `0%` GUI.
   - `*-cli` (`*ctl`): `0%` GUI, `0%` image decoder, `0%` `fw-runtime`/`core`/`host`/`gui`.
   - Cổng tự động: `python3 scripts/check_deps.py`.
3. **Không nhân bản L2 sang L3**: widget/helper dùng chung thuộc `crates/components/comp-*`.
4. **Cấu hình & trạng thái tách theo app + profile + instance** (`docs/CONFIG.md`); kênh dev cài
   song song qua `just install-dev`.
5. **16 luật UI** (`AGENTS.md` §4) + **spacing model theo app**: Card cho Viewer/Manager, Seamless cho Editor.
6. **Dev-first verification**: kiểm chứng hằng ngày trên bản `dev` (`target/debug`); chỉ `--release`
   khi có yêu cầu phát hành/benchmark.
7. **Kiểm chứng GUI**: phiên 2026-12-01 được phép chạy `verify_*.py` tự động; các bước đòi hỏi thao tác WM/OS thật ngoài script vẫn ghi `[manual]`.
8. **Document & Spec sync (`T21`)**: sau mỗi đợt hoàn tất phải cập nhật lại tài liệu & đặc tả (`docs/*`, `AGENTS.md`).

---

## 4. Nợ đang mở — xem backlog đầy đủ

Chi tiết, ước lượng và tiêu chí nghiệm thu: [`plans/technical-debt-and-remaining-work.md`](plans/technical-debt-and-remaining-work.md).

| ID | Hạng mục | Ưu tiên |
|---|---|---|
| T1 | Đóng nợ test Quick Edit / Export / Print (`verify_viewer_*`, `verify_phase5`) | ✅ |
| T2 | Chốt `Color & Light` khi Export/Print (nướng màu đồng bộ preview) | ✅ |
| T3 | Dọn dead code `EditTool::Transform` (`viewer-gui/src/components/quick_edit_panel.rs`) | ✅ |
| T4 | Wayland `xdg_activation_v1` + gom `window_focus` lên L2 cho cả 3 app | ✅ |
| T5 | Viewer Toolbar HUD Phase 2 (`Bottom`/`HUD`, `ToolbarConfig`, `hud_*`, 0 idle repaint) | ✅ |
| T6 | OCR/Translate Phase K (live preview), L (Dual/Vertical), M (định dạng khó), N (model lifecycle) | ⏸ Tạm ngưng |
| T7 | Editor Post-9E tools (`Crop`/`Brush`/`Eraser`/`Gradient`/`Eyedropper`/`Text`/`Shape`/`Pen`/`PathSelect`/`Transform`/`Adjustments`/`Filters`/`Align`) | ✅ Hoàn tất (`0.1.8-dev`; kế hoạch UX tiếp theo tại `editor-tools-select-and-dock-plan.md`) |
| T8 | Manager Batch & Plugins | ⏸ Tạm ngưng |
| T9 | L1 Child Process Supervisor + Flow Control | ⏸ Tạm ngưng |
| T10 | Windows IPC (`fw_ipc::server` cho `not(unix)`) | ⏸ Tạm ngưng |
| T11 | Kiểm chứng GUI GNOME Shell thật + Windows native | ⏸ Tạm ngưng |
| T12 | Hạ tầng test: `magick`/poppler trong CI, guard kích thước cửa sổ (`verify_window_guard.py`) | ✅ |
| T13 | Tài liệu đợt đầu (đã hoàn tất 2026-12-01) | ✅ |
| T14 | `cargo fmt --check` + ghim `rust-toolchain.toml` + `rustfmt.toml` | ✅ |
| T15 | Sửa co giãn `comp-egui-kit::dialogs` + `SizeBinding` + chuẩn hoá `export_dialog.rs` | ✅ |
| T16 | Phím tắt 3 app + `CropDraft`/`crop_xy_row` + Manhwa `Ctrl + Scroll` zoom | ✅ |
| T17 | Sửa lỗi & tái thiết kế UI OCR & Translate (`region_panel.rs` + multi-region + `plugin_ui.rs`) | ✅ |
| T18 | `Apply`/`Reset` Light & Color (`color_panel.rs`) + `save_edited_in_place` (nối T2) | ✅ |
| T19 | Đồng bộ Settings 3 app (`DEFAULT_SETTINGS_WIDTH=620`, `Print`, `Spring`, `Pin`, `Fill`) | ✅ |
| T20 | Promote dùng chung L2/L1 (`CommonUiPrefs`, `ThumbnailTexturePool`, `VolumeIoGate`, `fw-*`) | ✅ |
| T21 | Cập nhật lại toàn bộ Document & Spec sau từng đợt | ✅ |
| T22 | Thống nhất auto-close menu Options (`stay_open_ids: &[]`) đồng bộ 3 app | ✅ |
| T23 | Tab Settings `Plugins` thống nhất 3 app (enable/install/remove + modal tải AI model) | ✅ |

---

## 5. Kiểm chứng chuẩn

```bash
just check                                        # dep gate + fmt + clippy -D warnings + test (4/4 PASS)
just build all --with-headless                    # 3 app, 0% crate GUI ở protocol/core/host/headless
python3 scripts/verify_<vùng>.py                  # 9/9 PASS với verify_window_guard.py
```

- Kết quả mới nhất (`0.1.8-dev`, `2026-12-04`): `just check` **4/4 PASS**, `verify_phase9_editor.py` **PASS** (`16k_sparse_50` = `17.84 MiB` RSS, `0` idle GPU uploads, `0` pan/zoom recomposites, `gui_frame_ready_ms = 44.05 ms`) trên KDE Plasma Wayland (`1.25×`).
- Trên VM có cửa sổ bị WM ép nhỏ, `verify_window_guard.py` (`T12`) chạy `debug resize` trước hoặc tự chuyển `[manual]` skip nếu WM từ chối resize theo `AGENTS.md §2.1`.

---

## 6. Việc đang dở & Quyết định đã chốt (2026-12-01)

- **Đã chốt & hoàn tất**: `T1–T5`, `T12–T23` (bao gồm tái thiết kế OCR & Translate sidebar, Tab `Plugins` thống nhất 3 app, Toolbar HUD Phase 2, auto-close menu Options 3 app, `DEFAULT_SETTINGS_WIDTH = 620.0 pt`).
- **Đã tạm ngưng theo yêu cầu người dùng (`2026-12-01`)**: `T6`, `T7`, `T8`, `T9`, `T10`, `T11`.
