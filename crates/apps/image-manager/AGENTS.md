# Image Manager Agent Instructions (`crates/apps/image-manager/*`)

Đọc và tuân thủ đầy đủ `AGENTS.md` gốc và `.agents/skills/image-manager-engineer/SKILL.md` trước khi sửa code trong `crates/apps/image-manager/*`.

## Trọng tâm Bắt buộc
1. **Cô lập 3 tầng**:
   - `manager-protocol`, `manager-core`, `manager-host`, `manager-headless` tuyệt đối `0%` dependency GUI (`egui`, `eframe`, `rfd`, `comp-egui-kit`, `comp-egui-viewport`).
   - `manager-cli` (`photon-image-managerctl`) tuyệt đối `0%` GUI, `0%` image decoder, `0%` `fw-runtime`.
2. **Hiệu năng thư viện lớn `O(visible)`**:
   - Quét thư mục theo lô hợp tác & `d_type`-first qua `comp-dir-scan::browser` (`0` eager `stat()` trên tệp ẩn).
   - Render virtualized (`ScrollArea::show_rows`) cho `Grid`, `List` và `Details`, kết hợp thumbnail cache đa tầng (RAM LRU + bounded `comp-image::ThumbnailDiskCache` + GPU `ThumbnailTexturePool`).
3. **Tái sử dụng Shared Components (`comp-*`)**:
   - Mọi widget chung (`breadcrumbs_bar`, `filter_search_bar`, `thumbnail_card`, `list_row`, `details_table_header`, `details_table_row`, `sidebar_container_side`, `sidebar_panel`, `floating_panel`, `sidebar_splitter`, `settings_dialog`, `dialog_footer` / `DialogFooterSpec`, `dual_list_organizer_with_priority`, `popup_menu_with_options`, `confirm_dialog`, `modal_dialog`, `fs_ops`) dùng trực tiếp từ L2 (`comp-egui-kit`, `comp-egui-viewport`, `comp-dir-scan`, `comp-image`, `comp-open`).
4. **Sidebar, Floating Panel & Session UI State**:
   - Left Dock (`Quick Access`, `Explorer`) và Right Dock (`Preview`, `Info & Inspector`) trong suốt không viền ngoài, hỗ trợ **Float / Dock** (`floating_panel`), kéo-thả / `↑/↓` reorder, và `sidebar_splitter` (dưới che trên).
   - Lưu/khôi phục trạng thái bố cục & panel qua `ui_state.json` tuân theo `remember_ui_state` và `StartupFolderMode` trong `ManagerConfig` (`config.json`); Settings luôn dùng deferred staged draft.
5. **Spacing & Border Model — Card / Dashboard (bắt buộc cho Manager)**:
   - **Nguồn chuẩn**: primitive/style nằm ở `photon-framework/crates/components/AGENTS.md`; mục này chỉ ghi phần áp dụng cho Manager.
   - **Card, không Seamless**: Left Dock (`Quick Access`, `Explorer`) và Right Dock (`Preview`, `Info & Inspector`) là các đơn vị độc lập, luôn có gutter `>= DesignTokens::SPACE_SM` (`8pt`) giữa hai panel; không tile sát, không collapse border.
   - **Bất biến**: `lower.top() >= upper.bottom() + SPACE_SM`; splitter nằm trong gutter và không đè border panel; `padding` (`SPACE_SM`) chỉ dùng bên trong panel, không dùng để giả lập gap và ngược lại.
   - **Chrome theo phong cách dashboard hiện có**: nền gốc cửa sổ dùng `PaletteTokens::app_clear_color` (`bg_app`); wrapper `CentralPanel` và outer Left/Right Dock (`SidebarDockStyle::CardTransparent`) không tô nền riêng (`Color32::TRANSPARENT`) nên trùng hoàn toàn `bg_app`. Chỉ các khối chức năng (Cards, `TopBar`, `StatusBar`, `Address+Stage`) giữ màu `bg_surface` + radius, và vẫn luôn giữ gutter `>= SPACE_SM`.
   - **`Explorer` full-height spring**: `render_explorer_body` dùng `sidebar_spring` ở đáy và `min_height_pt`/`max_height_pt` tính theo phần chiều cao dư của Left Dock để `Explorer` luôn bung vừa hết phần dư (cây thư mục dài cuộn nội bộ, không tràn scrollbar toàn sidebar).
   - **Inset một lần**: `sidebar_container_side` nhận `top_inset`/`bottom_inset` đúng một lần theo vùng cửa sổ; panel đã nằm trong vùng central thì truyền `0`, không trừ lặp `top bar`/`status bar`.
   - **Floating = Card**: floating panel giữ border/radius/shadow; spring chỉ hấp thụ dư trong body, không thay panel gap.
   - **Kiểm chứng hình học**: `just check`, `verify_phase7_manager.py`, screenshot Dark/Light + `ui-tree` rect ở DPI `1.25×`, kiểm tra cả docked/collapsed/floating và kéo splitter.
6. **Kiểm chứng**: Sau mọi thay đổi, chạy `just check && just build manager --with-headless && python3 scripts/verify_phase7_manager.py` và kiểm tra trực quan screenshot OpenGL.
7. **Thao tác tay**: mục kiểm chứng cần resize / gỡ maximize / đổi theme bằng tay trên WM → **dừng, nhờ người dùng** thực hiện rồi kiểm chứng lại; không tự dựng workaround (Xvfb, DBus/WM script, vá `config.json` người dùng). Ghi `[auto]` / `[manual]` cho từng mục; `[manual]` chưa chạy thì ghi "chưa kiểm chứng + lý do", không tuyên bố đạt.
