# AI Agent Rules — Photon Editor (`crates/apps/image-editor/*`)

Tuân thủ đồng thời `AGENTS.md` gốc và `.agents/skills/image-editor-engineer/SKILL.md`.

## Kiến trúc & Ranh giới Bắt buộc

1. **6-Crate Isolation**:
   - `editor-protocol`: thuần DTO/command/query/event/config — `0` runtime/decoder/GUI deps.
   - `editor-core`: single authoritative owner cho `EditorDocument`, sparse `256×256` CoW `TiledSurface`/`TiledMask`, incremental compositor, Undo/Redo history với memory/step budgets — `0` GUI deps.
   - `editor-host`: lifecycle, IPC, journal, config/recent persistence, sandbox replay — `0` GUI deps.
   - `editor-headless`: pure headless service & replay runner — `0` GUI deps.
   - `editor-cli` (`photon-image-editorctl`): lightweight CLI controller (MCP is served by the unified L1 `photon-mcp` gateway) — `0` GUI, `0` image decoder, `0` `fw-runtime`/`editor-core`/`editor-host`/`rhai`.
   - `editor-gui` (`photon-image-editor`): `eframe/glow` + `comp-egui-kit` + `comp-egui-viewport` — chỉ giữ ephemeral UI state, interaction state và GPU tile pool.
2. **Non-Destructive & Tiled Canvas**:
   - Không clone full document cho mỗi edit; dùng metadata transaction + tile delta.
   - Không cấp phát full-canvas RGBA buffer cho empty layer hoặc CoW duplicate layer.
   - Không dùng full-document RGBA composite làm đường render mặc định cho mỗi frame.
   - Mọi công cụ chưa triển khai trong Phase 9 phải `disabled` / đánh dấu rõ chưa hỗ trợ, không tạo fake functionality.
3. **Config & UI Rules**:
   - `config.json` độc lập tại `~/.config/photon-image-editor[-dev]/config.json` tách biệt với `ui_state.json`.
   - Tuân thủ toàn bộ 16 Luật Thiết kế Giao diện Dùng Chung trong `AGENTS.md` gốc.
   - **Menu Completeness (Chuẩn Photoshop)**: Mọi chức năng/lệnh đã triển khai trong Photon Editor (quản lý tài liệu, clipboard, thao tác ảnh/canvas, layer, path, vùng nhìn, lưới, guideline, snap, panel, bộ lọc/tinh chỉnh, công cụ plugin…) bắt buộc phải có mục tương ứng trong hệ thống menu top bar (`File`, `Edit`, `Image`, `Layer`, `Path`, `Select`, `Filter`, `Tools`, `View`, `Window`, `Help`) kèm phím tắt đồng bộ. Không để tính năng bị ẩn chỉ có ở nút phụ hoặc phím tắt mà thiếu trên thanh menu.
   - **Quy tắc Đồng bộ Bắt buộc `Filter` Menu ↔ `All Filters` Dialog ↔ `Adjustment Layer`**:
     - Mọi bộ lọc / tinh chỉnh (Adjustment hoặc Spatial Filter) được thêm vào menu `Filter` **bắt buộc** phải có một mục tương ứng trong bảng danh mục tập trung `ALL_FILTER_CATALOG` (`filter_dialogs.rs`) để xuất hiện trong dialog **`All Filters…`** (với dropdown chọn bộ lọc ở phía trên) và đồng bộ 100% giữa menu `Filter`, dialog `All Filters…`, và `Adjustment Layer` (mở trực tiếp dialog với dropdown chuyển đổi loại tinh chỉnh không phá hủy). Không thêm filter/adjustment vào menu `Filter` mà thiếu trong `ALL_FILTER_CATALOG` (được kiểm tra tự động bằng unit test).
   - **Layer Properties Mở rộng (`LayerProperties`)**:
     - Mỗi layer có thể mang hoặc không mang `properties: Option<LayerProperties>` (`fill_opacity`, `color_tag`, `blend_if_enabled`/`blend_if_src_range`/`blend_if_dst_range`, `custom: BTreeMap<String, String>`), hiển thị trong tab `Properties` và sẵn sàng mở rộng cho Blend If / Layer Styles / Plugin metadata trong tương lai mà không phá vỡ schema.
   - **Plugin Registration cho Editor (`Tools` Menu & Right Dock)**:
     - Editor dùng chung L1 `fw_shell::plugin::AppPluginBridge` và L2 `comp_egui_kit::render_plugin_panel_body`. Mọi plugin có app profile `"editor"` (như `photon.dewatermark`, `photon.rembg`, …) tự động đăng ký panel (`sidebar_panels`) vào Right Dock / `Window` / `+` và đăng ký action/panel vào menu **`Tools`** + context menu canvas/layer.
   - **Quy tắc Dialog Tinh chỉnh / Bộ lọc (`Canvas Size`, `Image Size`, `Adjustments`, `Filter`)**:
     - Luôn dùng `modal_dialog_with_footer_opts` với `transparent_backdrop: true` (canvas giữ nguyên màu/độ sáng thật, không làm mờ scrim) và `auto_fit_height: true` (`fixed_height: None`) để tự động bung đủ chiều cao ngay khi mở ra, **không bị scroll** nếu viewport còn đủ chỗ.
     - Footer dùng `DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn])`: nút toggle **`Live Preview`** (mặc định `true`) nằm **bên trái cùng hàng** với cụm **`Apply | Cancel`** ở **bên phải**.
     - Mọi thao tác preview và `Apply` phải tương tác chính xác với **`SelectionMask`** (nếu có vùng chọn, chỉ tác động bên trong selection và hòa trộn theo feather/alpha của vùng chọn) và **`Layer` / `LayerEditTarget`** (`Pixels` hoặc `Mask`, tôn trọng `locked`/`alpha_lock`); chỉ ghi 1 bước Undo khi bấm `Apply`, bấm `Cancel`/`Esc` giữ nguyên `0` thay đổi.
4. **Spacing & Border Model — Seamless IDE Dock (bắt buộc cho Editor)**:
   - **Nguồn chuẩn**: primitive/style do L2 sở hữu (`photon-framework/crates/components/AGENTS.md`); mục này chỉ ghi phần áp dụng cho Editor. Không copy paint code sang L3.
   - **Docked = Seamless**: panel right dock tile sát nhau, **`0` gutter**, không border/radius/shadow ngoài, nền `bg_surface` liên tục; chỉ còn **1 hairline `1pt` dùng chung** giữa hai panel. Floating panel **luôn** quay lại `Card` chrome.
   - **Border collapse**: `panel_bottom == next_panel_top`, `gap_total = 0`, divider thuộc splitter chứ không thuộc panel. Không bao giờ có "viền panel trên + khe + viền panel dưới"; cấm lộ dải `bg_app` giữa các section.
   - **Splitter = divider**: visual `<= 1pt`, hit area `>= 6pt`, double-click reset giữ nguyên; ưu tiên overlay hit area sau khi vẽ panel, fallback band fill `bg_surface` nếu hit-test không ổn định.
   - **Padding nội bộ**: `DesignTokens::SPACE_SM` (`8pt`) giữ content cách divider và mép sidebar; header là section header (không phải card title bar), chỉ 1 divider nội bộ header/body.
   - **Inset một lần**: sidebar nằm trong vùng central → `top_inset_pt = bottom_inset_pt = 0.0`; không truyền `top_h`/`bot_h` lần nữa, không trừ thêm `4.0` trong `dock_h`.
   - **Spring**: `sidebar_spring` cho Tool Options/History (cuối body), `sidebar_spring_reserving` cho Layers (reserve = separator + control row + bottom padding). Spring chỉ hấp thụ dư trong body, không tạo gap giữa panel, không thay inset/margin, không đẩy control row chạm divider dưới.
   - **Bất biến kiểm chứng**: `(upper.bottom() - lower.top()).abs() <= 0.5`, `divider_count == 1`, `content_inset >= 8`, `controls.bottom() <= panel.bottom() - 8`; screenshot Dark/Light `[auto]` ở `1920×988` và kích thước nhỏ nhất hợp lệ `1200×775` (min `960×620 pt`), DPI `1.25×`, trạng thái docked/collapsed/floating/kéo splitter. `1024×620` là `[manual]` (dưới min size, cần người dùng tự resize).
   - **Ngoại lệ liền khối có chủ đích**: tab strip trong header, `segmented_control`, toolbar group — không áp gap.
5. **Object Select & Multi-object Align**:
   - `Select (V)` là công cụ mặc định, chọn và kéo object xuyên layer. `Move` là alias legacy cho protocol/replay. `Path Select (Shift+P)` nằm cùng `Pen / Bézier (P)` trong `grp-path` và chỉ chọn shape/path trên Vector Layer.
   - Path Select hỗ trợ chọn anchor và tay nắm Bézier riêng lẻ bằng click, mở rộng hoặc bớt vùng chọn bằng modifier, và quét nhiều anchor xuyên layer. Kéo hoặc dùng phím mũi tên để di chuyển các node đã chọn. Sửa hình học node trên shape chuyển shape sang path, có thể Undo trong một bước.
   - Object selection mang định danh layer cho từng item. Align/Distribute hỗ trợ layer-object và vector item trong cùng selection, mỗi lần thực thi một bước Undo.
   - Reference: `Auto` (union bbox ≥2, selection, else canvas), `Canvas`, `Selection`, `KeyObject` (item đầu/được chọn); distribute even ≥3, fixed gap ≥2.

5. **Dynamic Tabbed Right Dock (`TabbedSidebarDockState`)**:
   - **4 panel độc lập**: `tool_options`, `properties`, `history`, `layers`; group mặc định `["tool_options", "properties", "history"]` + `["layers"]`.
   - **`+` add-tab**: chỉ hiện khi còn panel đang đóng (`closed_tabs` khác rỗng); áp dụng cho cả group dock và group floating. Không hiển thị `+` giả khi đủ 4 tab.
   - **Context menu tab** (chuột phải, fallback chính xác): `Move Left` / `Move Right`, `Move Up` / `Move Down`, `Split to New Group Above` / `Below`, `Float Tab`, `Close Tab`.
   - **`Float Tab`**: nếu group có `>= 2` tab → tách đúng tab đó thành group mới rồi đặt floating; group chỉ 1 tab → toggle floating cho chính group đó.
   - **Kéo-thả tab**: ghost badge theo con trỏ, vạch dọc tại slot chèn, vạch ngang 3px ở mép tách; thả vào tab bar = Insert/Reorder (`move_tab_to_group`), thả vào mép trên/dưới = Split (`split_tab_to_new_group`).
   - **`Properties` là inspector context-sensitive**: `Vector` → Shape Properties; `Text` → Text Properties (nội dung, cỡ chữ, màu, căn lề, B/I); `Adjustment` → Adjustment Properties (label + `Edit…`); `Raster`/`Group` → thông tin layer (tên, X/Y, W×H, opacity).
   - **Persistence**: `ui_state.json` (`right_dock_groups`), migration tự động từ `right_dock` cũ; menu `Window` toggle từng panel và `Reset Workspace`.
   - **Thao tác tay**: mục kiểm chứng cần resize / gỡ maximize / đổi theme bằng tay trên WM → **dừng, nhờ người dùng** thực hiện rồi kiểm chứng lại; không tự dựng workaround (Xvfb, DBus/WM script, vá `config.json`/`ui_state.json` người dùng).
