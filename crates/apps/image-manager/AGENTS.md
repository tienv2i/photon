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
5. **Kiểm chứng**: Sau mọi thay đổi, chạy `just check && just build manager --with-headless && python3 scripts/verify_phase7_manager.py` và kiểm tra trực quan screenshot OpenGL.
