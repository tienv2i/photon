# Kế hoạch Đánh giá & Tái cấu trúc Kiến trúc Photon (Settings & L1/L2 Promotion)

> **Trạng thái**: **Đã hợp nhất vào kế hoạch tổng chuẩn** ([`technical-debt-and-remaining-work.md`](technical-debt-and-remaining-work.md), hạng mục `T15–T20`). Quy tắc UI 10–13 đã đưa vào [`AGENTS.md`](../../AGENTS.md) §4 & [`crates/components/AGENTS.md`](../../crates/components/AGENTS.md).
> **Ngày lập**: 2026-12-01
> **Lưu ý cập nhật tài liệu & spec**: Sau khi hoàn tất từng đợt trong bản kế hoạch này, bắt buộc cập nhật đồng bộ tài liệu & đặc tả (`docs/{COMPONENTS,CLI,CONFIG,ARCHITECTURE,STATE,TEST-REPORT,WALKTHROUGH,HANDOFF}.md`, `AGENTS.md`).

---

## 1. Tóm tắt Kiểm tra Settings Dialog (`image-viewer` vs các dialog khác & 2 app còn lại)

### 1.1 Viewer Settings so với các dialog khác
- **Shell & Layout**:
  - [settings_dialog.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/settings_dialog.rs#L219-L227) dùng [`settings_dialog`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L740-L915): chiều cao cố định theo viewport `(rect.height() - 64.0).clamp(180.0, 520.0)`, 4 tab cuộn ngang, thân tab `ScrollArea::both()`, không đổi kích thước khi chuyển tab.
  - Các dialog khác như [export_dialog.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L266-L276), [`confirm_dialog`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L3777-L3784) (Viewer), `Rename Entry` / `Create New Folder` / `Keyboard Shortcuts` ([image-manager/main.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-manager/gui/src/main.rs#L2068-L2236)), `New Document` / `Rename Layer` / `Flatten Layers` ([image-editor/main.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/main.rs#L1568-L1749)) dùng `modal_dialog_with_footer` (`auto_sized()`, `ScrollArea::vertical()`).
- **Footer & Staged Draft**:
  - Settings dùng `DialogFooterSpec::restore_ok_cancel_apply(is_dirty)` + `ViewerSettingsDraft` lưu trong `ctx.data` (`Id::unique("viewer_settings_draft_state")`). Cả child [`color_picker_dialog`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/color_picker.rs#L109-L114) và OS companion picker (`apply_picked_companion_command_to_draft`) đều ghi vào `draft`, chỉ commit khi bấm `Apply` hoặc `OK`.
  - Export dùng footer `Reset` — `Export/Print | Cancel` (không `Apply`, có điều kiện `out_body_can_confirm`); Confirm dùng `ok_cancel`; Shortcuts dùng `close_only`.
- **Modal Layering & `Esc`**:
  - Viewer Settings gọi `color_picker_dialog` (`Order::Tooltip`) trước `settings_dialog` (`Order::Foreground`) khi picker đang mở (`handled_picker_before`) để `Esc` đóng picker trước.
- **Control đặc thù của Viewer Settings**:
  - `Viewport Background` (`preset_color_dropdown` + `color_picker_dialog`), `Toolbar Icon Size` (`labeled_scrubber` `20..256 pt`), `Open Image` (`Immediate | Decode First`), `Startup Sizing` (`AutoFit | Last State | Fixed`), `Window Policy` (`Multi-Window | Reuse Single`), `AutoFit Max Screen`, `Quick Actions` dùng `dual_list_organizer_with_priority` với `OrganizerHeight::Fill` và 2 mục `repeatable: true` (`Separator`, `Spring`), tab `I/O & Cache` (Prefetch, Startup/Overlay Filmstrip, Filmstrip Height, GPU Tile Budget).

### 1.2 So sánh 3 Settings Dialogs & Điểm bất nhất cần xử lý

| Hạng mục | Image Viewer | Image Manager | Image Editor |
|---|---|---|---|
| **Width** | `490.0 pt` | `490.0 pt` | `510.0 pt` |
| **Background picker** | `Viewport Background` | Không có | `Canvas Background` |
| **Toolbar Icon Size** | Có (`labeled_scrubber`) | Không | Không |
| **GPU Acceleration toggle** | Có + restart caption | Có + restart caption | **Thiếu** toggle & restart caption |
| **Anti-Aliasing mục 3** | `"4x MSAA"` | `"4x MSAA"` | `"High"` (`AntiAliasingMode::HighQuality`) |
| **Min Window Size** | Có (`380..1920 × 300..1440`) | Có (`480..1920 × 360..1440`) | **Thiếu** |
| **Startup Folder + Browse** | Không | `ComboBox` + `setting_input_action_row` | Không |
| **Companion Apps** | 2 (Editor, Manager) | 3 (Viewer, Editor, Manager) | 2 (Viewer, Manager) |
| **Quick Actions organizer** | `dual_list_organizer_with_priority`, `OrganizerHeight::Fill`, `Separator` + `Spring` | `dual_list_organizer` (**không có Pin**), `252.0`, `Separator` | `dual_list_organizer_with_priority`, `240.0`, `Separator` |
| **I/O Profile** | Có (`IoModeSetting`) | Có (`IoModeSetting`) | Không (chỉ Undo/Tile budgets) |
| **Semantic (`ui-tree`)** | Đầy đủ nhất; rect lấy `ctx.content_rect()` | Rect lấy `area_rect(win_id)` | Tab ID dùng `settings-tab-{tid}` thay vì `{idx}`; rect lấy `ctx.content_rect()` |

**Các vấn đề cụ thể phát hiện được trong code**:
1. **Nhãn sai bản chất kỹ thuật**: Viewer và Manager ghi `"4x MSAA"` cho `AntiAliasingMode::HighQuality`, trong khi [`apply_anti_aliasing`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/theme.rs#L73-L90) chỉ chỉnh `tessellation_options.feathering_size_in_pixels = 1.5`.
2. **Dead code trong Editor Settings**: `open_canvas_bg_picker` được gán `true` ở [editor/settings_dialog.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/components/settings_dialog.rs#L290) rồi reset `false` ở [dòng 581](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/components/settings_dialog.rs#L581) trước khi return, khiến nhánh `settings_out.open_canvas_bg_picker` trong [image-editor/main.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/main.rs#L1554-L1558) không bao giờ chạy.
3. **`FontChoice::CustomFile` thiếu UI**: Cả 3 app có trường `custom_font_path` trong prefs/config nhưng chưa có hàng `setting_input_action_row` để chọn tệp font khi cần.
4. **Thiếu đồng bộ `Manager` Pin & `Editor` GPU/Min-Size**: Manager chưa hỗ trợ Pin priority trong Quick Actions; Editor thiếu GPU Acceleration toggle và Min Window Size trong Settings; `settings-dialog` rect ở Viewer/Editor đang truyền `ctx.content_rect()` thay vì `area_rect(win_id)`.

### 1.3 Lỗi Thiết kế, Layout & Logic của Export / Print Dialog (`export_dialog.rs`) so với Settings

[export_dialog.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs) hiện lệch chuẩn rõ rệt so với [settings_dialog.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/settings_dialog.rs) và `AGENTS.md` §4:

1. **Vi phạm Grid 2 cột & Luật UI (`AGENTS.md` §4)**:
   - Dùng `ui.checkbox(...)` nguyên thủy ([dòng 561–566](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L561-L566), [601–614](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L601-L614), [776](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L776), [815](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L815)) thay vì `setting_toggle_row` + `toggle_switch`, làm lẫn lộn toggle căn trái và row căn phải.
   - Dùng `.small()` cho heading (`"Content"`, `"{format} options"`, `"PDF page"` ở [dòng 596–600](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L596-L600), [670–674](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L670-L674), [832–836](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L832-L836)) thay vì `section_heading`.
   - Cắt mép phải chung: 8 `ComboBox` (`Format`, `Background`, `PNG Compression/Filter`, `TIFF Compression`, `ICO Max Size`, `PDF Paper/Fit`) bị ép `.width(ctrl_w.min(180.0))` ([dòng 442](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L442), [652](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L652), [685](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L685), [701](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L701), [747](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L747), [765](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L765), [842](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L842), [856](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L856)) trong khi `Output File`, `Quality`, `Margin`, `Printer` dùng đủ `ctrl_w`.
   - `segmented_control(ui, &tabs, selected, 26.0)` ([dòng 394](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L394)) hardcode height `26.0` (lệch `DesignTokens::CONTROL_HEIGHT = 28.0`) và co ngắn căn trái.
2. **Lỗi Layout & State Cửa sổ**:
   - **Đổi `title` khi đổi mode** ([dòng 245–248](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L245-L248)): `"Export Image"` ↔ `"Print Image"` làm đổi `win_id` / `backdrop` / `ScrollArea` ID trong `modal_dialog_with_footer` → mất vị trí kéo, mất resize, giật re-center.
   - **Nhảy chiều cao liên tục**: dùng `modal_dialog_with_footer` (`auto_sized()`) thay vì chiều cao ổn định khi chuyển tab/format/tùy chọn.
   - **Return sớm khi `!cups_available`** ([dòng 411–417](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L411-L417)): ép đổi `format = Pdf` và bỏ render nửa dưới dialog trong 1 frame.
   - **Tràn/cắt chữ**: text cảnh báo `"No CUPS queues found..."` ([dòng 510–518](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L510-L518)) nằm trong `ctrl_w` cố định cao `28.0 pt` của `setting_row`; dòng `Last: ... · {} B` ([dòng 630–637](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L630-L637)) không `truncated_label` và không dùng `format_bytes`.
3. **Lỗi Nút Footer, `Esc`, Trạng thái & T2**:
   - Nút `OK` (`Export`/`Print`) ở [dòng 260](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L260) không gọi `.with_enabled(body_ok)`, trái ngược với semantic node ở [dòng 286](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L286) (UI vẫn sáng Primary nhưng bấm không chạy).
   - `modal_dialog_with_footer` chưa hỗ trợ `Key::Escape` để đóng như `settings_dialog`.
   - `Print` với `destinations == Some(&[])` vẫn cho `out_body_can_confirm == true` ([dòng 1021](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L1021)).
   - Chuyển sang `Print` ghi đè `draft.format = Pdf` và dùng chung `draft.output` với `PDF Path`; quay lại `Export File` không khôi phục format/path trước đó.
   - `Include Color & Light adjustments` mặc định bật nhưng [dòng 126](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L126) truyền `color: None` (liên quan nợ **T2**).

---

## 2. Các nguyên tắc áp dụng cho Photon

1. **Kiến trúc 3 tầng một chiều (`L3 → L2 → L1`) & Cô lập 6-crate mỗi app** ([AGENTS.md](file:///mnt/sdd-data/Projects/photon/AGENTS.md), [ARCHITECTURE.md](file:///mnt/sdd-data/Projects/photon/docs/ARCHITECTURE.md), `scripts/check_deps.py`).
2. **Application-Driven Promotion (Rule of Two)**: Chỉ đẩy xuống L1/L2 khi ≥ 2 app dùng chung; khi đã trùng lặp ở ≥ 2 app thì hợp nhất về L1/L2, không giữ bản sao L3.
3. **Single Execution Path & Determinism**: Mọi lệnh (GUI, CLI `*ctl`, MCP, Scenario) đi qua cùng `AppCore` (`Envelope<C>` → `dispatch` → `Journal`), config đọc & `sanitized()` một chiều khi khởi động, tách biệt `ui_state.json`.
4. **9 Luật Thiết kế UI Dùng Chung (`comp-egui-kit`)** ([AGENTS.md §4](file:///mnt/sdd-data/Projects/photon/AGENTS.md#L80-L90)): `segmented_control` (2–3 mục) vs `ComboBox` (≥ 4 hoặc `Custom…`), Settings grid 2 cột canh phải, Deferred Staged Draft, Modal layering (`Order::Middle` < `Foreground` < `Tooltip`), spacing model riêng theo app (`CardTransparent` vs `Seamless`) và 3 lớp màu (`bg_app`, `bg_surface`/`bg_elevated`, `bg_canvas`).
5. **Hiệu năng Runtime**: Repaint-on-Demand (`0%` idle), Anti-Double-Scaling DPI (4 bất biến), `BuiltinNotoOnly` lúc boot, lazy `dlopen` codec nặng, Adaptive I/O (`VolumeIoGate`), atomic write.
6. **Single Semantic/Rect Source & Truth-in-Labeling**: L2 `settings_dialog` tự xuất `dialog_rect` thật và chuẩn hoá semantic ID; nhãn UI phản ánh đúng hành vi thực tế.

### 2.1 Đề xuất bổ sung vào Bộ nguyên tắc (`AGENTS.md` §4 & `crates/components/AGENTS.md`)

Phần dưới đây là các quy tắc **chưa có hoặc mới chỉ áp dụng cục bộ**, đề xuất bổ sung khi chỉnh sửa tài liệu/code sau này:

- [ ] **Quy tắc 10 — Định danh ổn định & Chiều cao ổn định cho mọi Multi-Mode Dialog**:
  - Cấm dùng chuỗi thay đổi theo tab/mode làm `title` định danh `win_id` của `modal_dialog*` (hoặc phải tách `id_salt` cố định khỏi `title`).
  - Mọi dialog có nhiều mode hoặc số hàng thay đổi theo lựa chọn (như Export/Print) phải giữ chiều cao ổn định (`fixed_height` hoặc tab container) thay vì `auto_sized()` nhảy kích thước liên tục.
- [ ] **Quy tắc 11 — Chuẩn `Esc` / `Enter` & Không early-return trong Dialog Body**:
  - Mọi blocking modal (`modal_dialog`, `modal_dialog_with_footer`, `settings_dialog`) hỗ trợ `Key::Escape` để đóng theo đúng thứ tự layering (`Order::Tooltip` child modal đóng trước `Order::Foreground` dialog).
  - Cấm `return` sớm giữa closure render body làm chớp mất nửa dưới dialog khi đổi trạng thái.
- [ ] **Quy tắc 12 — Đồng bộ `enabled` Footer & Capability Honesty cho UI chung**:
  - Mọi `DialogFooterButton` có điều kiện xác nhận bắt buộc gọi `.with_enabled(can_confirm)` khớp 100% với `SemanticNode::enabled` trong `ui-tree`.
  - Mở rộng quy tắc Capability Honesty từ Editor ra cả 3 app: không bật mặc định hoặc cho thao tác control khi backend chưa nối thực thi (ví dụ `Include Color & Light adjustments` khi `color: None`).
- [ ] **Quy tắc 13 — Ràng buộc Hình học của `setting_row`, Cô lập State theo Mode & Semantic Rect thật**:
  - Tuyệt đối không dùng `ui.checkbox(...)` rời trong dialog cấu hình/tác vụ; không đặt text cảnh báo dài nhiều dòng vào cột phải `ctrl_w` cố định cao `28.0 pt` của `setting_row` (dùng `status_banner` / full-width block riêng); dùng `truncated_label` + `format_bytes` cho dòng tóm tắt path/dung lượng; không dùng `DesignTokens` literal tùy tiện (`26.0` thay cho `CONTROL_HEIGHT = 28.0`) hay `.min(180.0)` làm gãy mép phải.
  - State nháp của từng mode trong cùng một dialog phải tách biệt (chuyển sang mode khác không được ghi đè lựa chọn của mode cũ).
  - L2 dialog shell (`settings_dialog`, `modal_dialog_with_footer`) trả về `dialog_rect: Option<Rect>` từ `area_rect(win_id)` để toàn bộ app dùng làm nguồn sự thật cho `ui-tree`.

---

## 3. Kế hoạch Tái cấu trúc & Đưa Components xuống L1 / L2 (chưa thực thi)

### Giai đoạn 1 — Dọn trùng lặp có sẵn & Sửa bất nhất Settings (L2/L3, rủi ro thấp)
- [ ] **Thay `ThumbnailTextureCache` của Viewer bằng `comp_egui_viewport::ThumbnailTexturePool`**:
  - Thêm setter/builder `with_max_uploads_per_frame(usize)` trên [`ThumbnailTexturePool`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-viewport/src/thumb_pool.rs#L28-L80) (hỗ trợ mức `3` của Viewer và `4` của Manager).
  - Xoá [viewer/thumbnail_textures.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/thumbnail_textures.rs) và chuyển `filmstrip.rs` / `main.rs` sang `ThumbnailTexturePool`.
- [ ] **Dùng chung `format_bytes`**:
  - Đưa `format_bytes` ra module chung của `comp-dir-scan` (ví dụ `comp_dir_scan::format`) hoặc `comp-open`, xoá bản trùng ở [viewer/inspector_panel.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/inspector_panel.rs#L199-L209).
- [ ] **Chuẩn hoá Settings Dialog ở cả 3 app**:
  - Thêm `pub dialog_rect: Option<Rect>` vào [`SettingsDialogResponse`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L723-L732) (lấy từ `area_rect(win_id)`) để Viewer/Manager/Editor không tự fallback về `ctx.content_rect()`.
  - Thống nhất semantic ID tab (`settings-tab-{idx}` hoặc `{id}` đồng nhất cả 3 app + cập nhật test/scripts liên quan).
  - Xoá dead code `open_canvas_bg_picker` ở Editor ([settings_dialog.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/components/settings_dialog.rs#L165) & [main.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/main.rs#L1554-L1558)).
  - Chốt lại nhãn `AntiAliasingMode::HighQuality` (`"High"` / `"High Quality"` thay cho `"4x MSAA"`), kiểm tra có cần bổ sung `GPU Acceleration` & `Min Window Size` cho Editor và Pin priority (`dual_list_organizer_with_priority`) cho Manager hay không.
  - Thêm method helper `SemanticCollector::push_node(...)` ở `comp-egui-viewport` thay cho `push_semantic` riêng của Editor và struct literal lặp ở Viewer/Manager.
- [ ] **Chuẩn hoá & sửa lỗi Export / Print Dialog (`viewer/export_dialog.rs` + `modal_dialog_with_footer`)**:
  - Giữ `win_id` ổn định (không đổi `title` theo `ExportMode` hoặc tách `id_salt` khỏi `title` trong `modal_dialog_with_footer`), và bổ sung xử lý `Key::Escape` trong `modal_dialog_with_footer` (tương tự `settings_dialog`).
  - Thống nhất dùng `section_heading`, `setting_toggle_row` (thay `ui.checkbox`), full `ctrl_w` cho mọi `ComboBox` (bỏ `.min(180.0)`), `segmented_control_sized` (hoặc `settings_dialog` tab bar) với `DesignTokens::CONTROL_HEIGHT`, chiều cao ổn định không nhảy khi đổi format.
  - Sửa nút `OK` (`.with_enabled(body_ok)`), sửa điều kiện `Print` khi `destinations` rỗng, bỏ early-return chớp frame khi `!cups_available`, tách riêng `output` / `format` giữa Export và Print, `truncated_label` + `format_bytes` cho dòng `Last:`, và chốt **T2** cho checkbox `Include Color & Light adjustments`.

### Giai đoạn 2 — Đưa Components dùng chung xuống **L2** (`crates/components/`)
- [ ] **`comp-egui-kit::window_focus` (Backlog T4)**:
  - Hợp nhất [viewer/window_focus.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/window_focus.rs) và [manager/window_focus.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-manager/gui/src/window_focus.rs) thành `comp_egui_kit::window_focus` (nhận `HasDisplayHandle + HasWindowHandle` để không kéo `eframe`), xoá 2 file ở L3 và tích hợp cho `image-editor`.
- [ ] **`comp-egui-kit` Common UI Prefs & Settings Sections**:
  - Tách `CommonUiPrefs` (theme, UI/font scale, font choice/custom path, SVG icons, hardware acceleration, anti-aliasing, `font_policy()`) dùng chung cho `ViewerUiPrefs`, `ManagerUiPrefs`, `EditorUiPrefs`.
  - Tách `appearance_settings_section` & `companion_apps_section` + helper đồng bộ footer/tab semantic nodes vào `comp-egui-kit`.
- [ ] **`comp-dir-scan` Adaptive I/O Gate (`VolumeIoGate`)**:
  - Chuyển [`VolumeIoGate`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/core/src/io_admission.rs#L1-L100) từ `viewer-core` xuống `comp-dir-scan` (0% GUI, tái dùng `probe_storage_profile`) để cả Viewer và Manager dùng chung cho `IoModeSetting`.
- [ ] **`comp-image` Thumbnail RAM LRU & Negative Cache**:
  - Đưa `ThumbKey` + `ByteWeightedRamLru` + negative cache (`15s` TTL) dùng chung giữa [viewer/thumbnail_coordinator.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/thumbnail_coordinator.rs) và [manager/thumbnail_coordinator.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-manager/gui/src/thumbnail_coordinator.rs) xuống `comp-image` (giữ phần UI/GPU ở `comp-egui-viewport`).
- [ ] **`comp-egui-kit` Quick Actions Overflow Engine & `PendingDialog` Scrim Helper**:
  - Trừu tượng hóa logic sắp xếp Quick Actions (`Separator`, `Spring`, `pinned` demotion, overflow popup) lặp ở 3 `top_bar.rs`.
  - Gom pattern kiểm tra danh sách `PendingDialog::is_open()` + `paint_modal_lock_scrim` + semantic node `"modal-lock-scrim"` lặp ở 3 `main.rs`.

### Giai đoạn 3 — Đưa Hạ tầng dùng chung xuống **L1** (`crates/framework/`)
- [ ] **`fw-protocol`: Shared Config & Appearance DTOs**:
  - Gom `ConfigThemeMode`, `ConfigFontChoice`, `ConfigAntiAliasingMode`, `IoModeSetting` và `CommonAppearanceConfig` (kèm `sanitized()`) từ 3 `*-protocol/src/config.rs` xuống `fw-protocol`. *(Lưu ý: cần giữ tương thích serde với `config.json` hiện hữu của từng app, đặc biệt `ConfigFontChoice` của Viewer).*
- [ ] **`fw-storage` / `fw-shell`: Host Identity & Config Resolution Helpers**:
  - Trích `resolve_app_identity`, `resolve_app_config_path`, `load_sanitized_config`, `save_sanitized_config`, đọc `XDG_ACTIVATION_TOKEN` từ 3 `*-host/src/lib.rs` thành generic helpers ở L1.
- [ ] **`fw-cli`: Common CLI Flags & Config/Status/MCP Boilerplate**:
  - Gom struct cờ toàn cục (`--profile`, `--sandbox-dir`, `--instance`, `--timeout-ms`, `--expected-revision`, `--idempotency-key`, `--pretty`) và các subcommand offline lặp lại ở 3 `*-cli/src/main.rs`.
- [ ] **`fw-shell` / `fw-protocol`: Child Process Supervisor & Flow Control (Backlog T9)**:
  - Viết RFC trước khi sửa L1; tổng quát hoá cơ chế spawn, readiness handshake, heartbeat, cancel lease, graceful shutdown và orphan cleanup cho plugin/worker xuyên app.

*(Giữ lại ở L3: `TiledSurface`/`blend.rs`/`compositor` của Editor, Filmstrip/Quick Edit/Region OCR UI của Viewer, Views/Explorer của Manager — chỉ chuyển xuống L2 nếu xuất hiện app thứ 2 có cùng nhu cầu).*

---

## 4. Danh mục Yêu cầu Người dùng Đưa vào Kế hoạch (Chi tiết từng mục)

### Yêu cầu 1: Tính năng `Ctrl + Scroll` để Zoom In / Out trong Manhwa Viewer

#### 1.1 Kết quả kiểm tra hiện trạng (chỉ đọc)
- Trong [canvas_stage.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/canvas_stage.rs#L246-L258), chế độ `ViewerViewMode::Vertical` đã có đoạn bắt `Ctrl + Scroll` (`i.modifiers.ctrl || i.modifiers.mac_cmd`, `raw_wheel_scroll_y`, `i.zoom_delta()`, `compute_scroll_zoom_factor`) → phát `ViewerCommand::ZoomBy { factor }`.
- [`compute_manhwa_strip_layout`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-viewport/src/reader.rs#L192-L253) nhân `col_w = (base_col_w * zoom.clamp(0.2, 6.0)).max(180.0)` và [status_bar.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/status_bar.rs#L82-L84) hiển thị `strip {:.0}%`.

#### 1.2 Lỗi cần sửa phát hiện được
1. **Mất hover trên `canvas_rect` (`resp.hovered()` sai)**: [dòng 241](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/canvas_stage.rs#L241) cấp `resp` bằng `Sense::hover()`, nhưng `ScrollArea` ([dòng 306](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/canvas_stage.rs#L306)) và mỗi trang `p_resp` (`Sense::click()`, [dòng 393](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/canvas_stage.rs#L393)) nằm đè lên trên, khiến `resp.hovered()` bị mất hover khi trỏ lên trang/vùng cuộn.
2. **Không khóa wheel scroll của `ScrollArea` khi giữ `Ctrl`**: `ScrollArea` vẫn giữ `ScrollSource::ALL` ([dòng 310–314](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/canvas_stage.rs#L310-L314)), có thể vừa zoom vừa cuộn dọc khi cuộn chuột.
3. **Không pan / cuộn ngang được khi zoom > 100%**: Dù [dòng 321](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/canvas_stage.rs#L321) tính `content_w = canvas_rect.width().max(col_w + 16.0)`, container đang là `ScrollArea::vertical()` nên không cuộn/kéo ngang được phần ảnh tràn hai bên.
4. **Trôi vị trí đọc khi zoom (Scroll-anchor drift)**: `ScrollArea` giữ `scroll_offset.y` tuyệt đối theo pixel khi `total_h` co giãn theo `zoom`, làm nhảy trang đọc (lên trên khi zoom in, xuống dưới khi zoom out) và có thể kích hoạt nhầm `ManhwaChromeHeadroom`.
5. **Lệch biên zoom giữa Core và Layout (Dead-zone)**: [viewer-core](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/core/src/lib.rs#L44-L45) clamp `state.zoom` ở `[0.05, 64.0]` (và status bar in tới `6400%`), trong khi `compute_manhwa_strip_layout` clamp cứng `[0.2, 6.0]` ([reader.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-viewport/src/reader.rs#L231)).

#### 1.3 Tính năng / Thiết kế cần thêm & sửa vào kế hoạch
- [ ] Thay `resp.hovered()` bằng kiểm tra con trỏ nằm trong `canvas_rect` (kèm `!block_canvas_pointer` và không có widget/overlay khác chặn trên layer cao hơn) để `Ctrl + Scroll` / `Cmd + Scroll` / pinch hoạt động ổn định trên toàn vùng đọc Manhwa.
- [ ] Khi `ctrl_held` (hoặc đang zoom bằng `Ctrl + Scroll`), tạm vô hiệu `ScrollSource::WHEEL` (chỉ giữ drag/none) để `ScrollArea` không cuộn dọc đồng thời với thao tác zoom.
- [ ] Chuyển `ScrollArea::vertical()` sang `ScrollArea::both()` (bật thanh cuộn ngang khi `col_w > canvas_rect.width()`, cho kéo pan 2D mượt).
- [ ] Bổ sung **Zoom-Anchored Scroll Compensation**: trước/sau khi `zoom` đổi, tính lại `scroll_offset` `(x, y)` neo theo vị trí con trỏ chuột (hoặc tâm viewport nếu zoom qua phím/toolbar) và đánh dấu `programmatic_jump` để `ManhwaChromeHeadroom` không ẩn/hiện nhầm toolbar.
- [ ] Đồng bộ biên zoom Manhwa (`MIN_MANHWA_ZOOM = 0.2`, `MAX_MANHWA_ZOOM = 6.0` hoặc thống nhất rõ ràng ở `viewer-core` / UI) để `state.zoom` & `status_bar` khớp 100% với layout thực tế, và đảm bảo phím/nút Reset Zoom (`1:1` / `Fit`) trả `zoom = 1.0` mượt mà.
- [ ] Bổ sung test đơn vị cho zoom anchor math (neo `y` & `x` giữ nguyên điểm ảnh dưới con trỏ) và kiểm tra thủ công `[manual]` cuộn + `Ctrl + Scroll` + pan ngang trên bản dev.

---

### Yêu cầu 2: Menu `Export / Print`, Quick Action `Print`, `To Top` / `To Bottom` & Đồng bộ Quick Tool Settings (cả 3 app)

#### 2.1 Kết quả kiểm tra hiện trạng (chỉ đọc)
1. **Menu `Export / Print` & `More Tools` trong Viewer** ([viewer/main.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L3320-L3440)):
   - Dropdown của nút Settings (`ws_entries`) đã có `"ws-export"` (`"Export / Print…"`, shortcut `"Ctrl+Shift+E"`, `Icon::Print`) ở [dòng 3320–3326](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L3320-L3326).
   - Menu con `"More Tools"` (`ws_more_tools`) lại có thêm `"ws-more-print"` (`"Print…"`, shortcut `"Ctrl+P"`, `Icon::Print`) ở [dòng 3380–3388](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L3380-L3388), gây trùng lặp/phân mảnh cùng một luồng dialog Export/Print.
2. **Nút `Print` trong Quick Actions của Viewer**:
   - [`ViewerQuickActionId`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/protocol/src/config.rs#L530-L605) hiện có 32 mục, **chưa có** `Print` (hoặc `Export`). [`ToolbarAction`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/top_bar.rs#L65-L94), `DEMOTION_ORDER`, và `viewer_quick_icon` cũng chưa có.
3. **Nút `To Top` / `To Bottom` trong Quick Actions Settings**:
   - Trong [`dual_list_organizer_with_priority`](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/widgets.rs#L1562-L1681), L2 **đã cài sẵn** 4 nút ở cột phải (`Icon::ArrowToTop` "Move to Top", `Icon::ArrowUp`, `Icon::ArrowDown`, `Icon::ArrowToBottom` "Move to Bottom") và `DualListMove::{ToTop, Up, Down, ToBottom}`.
   - Cần kiểm tra trực quan `[manual]` + `ui-tree` hiển thị icon `ArrowToTop`/`ArrowToBottom` (cả Vector & SVG) và kích thước nút khi `box_total_h < 136.0` ở cả 3 app, đồng thời kiểm tra lại nếu người dùng muốn vị trí/nhãn hoặc nút riêng rõ hơn.
4. **Sự lệch pha cơ chế Quick Tool Settings giữa 3 app**:
   - **Co giãn chiều cao**: Viewer dùng [`OrganizerHeight::Fill`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/settings_dialog.rs#L728), trong khi Manager dùng cố định [`252.0`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-manager/gui/src/components/settings_dialog.rs#L623) và Editor dùng cố định [`240.0`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/components/settings_dialog.rs#L491).
   - **`Spring` item**: Chỉ có ở Viewer (`ViewerQuickActionId::Spring`, `repeatable: true`, `sanitized()` thu gọn spring đầu/cuối/liền kề, `ToolbarSlot::Spring` chia khoảng dư trong `top_bar.rs`); Manager (`ManagerQuickActionId`) và Editor (`EditorQuickActionId`) **chưa có `Spring`**.
   - **`Pin` priority & overflow**: Viewer và Editor có `pinned` + `dual_list_organizer_with_priority`, riêng **Manager** dùng `dual_list_organizer` (**không có `Pin`**, `ManagerQuickActionConfig` không có `pinned`, `top_bar.rs` dùng `QUICK_DEMOTION_ORDER` cứng).
   - **Tính toán layout & overflow**: Mỗi app tự viết lại một bộ logic riêng trong `top_bar.rs` (Editor hardcode width `28.0`/`10.0`, Viewer dùng `ToolbarSlot`, Manager dùng `ordered_quick_groups`).

#### 2.2 Tính năng cần thêm & lỗi cần sửa vào kế hoạch
- [ ] **Viewer Settings Dropdown & More Tools**:
  - Gỡ `"ws-more-print"` khỏi `ws_more_tools` (`More Tools` chỉ giữ `Open in Image Editor`, `Open With…`, `Toggle Fullscreen`, `Back to Manager`).
  - Đưa/chuẩn hoá mục `Export / Print…` (`ws-export`) trong menu dropdown của nút Settings (`ws_entries`, kiểm tra vị trí & shortcut `Ctrl+Shift+E` / `Ctrl+P`).
- [ ] **Quick Action `Print` cho Viewer**:
  - Thêm `ViewerQuickActionId::Print` (mở Export/Print dialog ở mode/tab Print hoặc Export/Print thống nhất), cập nhật `ToolbarAction::Print`, `DEMOTION_ORDER`, `viewer_quick_icon`, `ALL` (32 → 33 mục) và các test/verify liên quan (`verify_phase8_containers_and_streaming.py`).
- [ ] **Kiểm tra & Hoàn thiện `To Top` / `To Bottom` cho cả 3 app**:
  - Xác nhận hoạt động & độ hiển thị của `ArrowToTop` / `ArrowToBottom` trong `dual_list_organizer_with_priority` ở cả Vector và SVG mode trên cả 3 app; bổ sung semantic ID / unit test cho `ToTop` và `ToBottom` trong `comp-egui-kit` và `ui-tree` nếu còn thiếu.
- [ ] **Đồng bộ cơ chế Quick Actions & Quick Tool Settings cho cả 3 app (L1/L2/L3)**:
  - Thêm **`Spring`** (`repeatable: true`) vào `ManagerQuickActionId` và `EditorQuickActionId` kèm sanitizer chung (thu gọn `Spring` đầu/cuối/liền kề, không cho pin `Separator`/`Spring`, giữ backward-compat `config.json`).
  - Nâng cấp **Manager** lên `dual_list_organizer_with_priority` + thêm `pinned: Vec<ManagerQuickActionId>` vào `ManagerQuickActionConfig`.
  - Chuyển cả **Manager** và **Editor** sang **`OrganizerHeight::Fill`** (đưa các dòng chú thích hướng dẫn lên *phía trên* danh sách như Viewer để không bị `Fill` đè/đẩy tràn).
  - Rút trích **Quick Actions Slot & Overflow Engine** dùng chung xuống **`comp-egui-kit`** (`Separator`, `Spring` chia đều khoảng dư, `Pin`-aware demotion order, giữ group/button sizing theo `DesignTokens`) để 3 `top_bar.rs` dùng chung một cơ chế nhất quán.

---

### Yêu cầu 3: Đồng bộ Thiết kế & Co giãn Dialog / Settings cho cả 3 App (Ưu tiên L1 / L2)

#### 3.1 Kết quả kiểm tra nguyên nhân gốc tại tầng L2 (`comp-egui-kit`)
Nhiều lỗi co giãn và lệch thiết kế hiện nằm ở L2 ([custom.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs), [color_picker.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/color_picker.rs)), sửa trực tiếp tại L2 sẽ giải quyết đồng loạt cho cả 3 app:
1. **`modal_dialog` & `modal_dialog_with_footer` không giãn nội dung khi kéo rộng hơn `default_width`**:
   - Ở [custom.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L608-L627) và [dòng 682–700](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L682-L700), `ui.set_width(body_w.min(ui.available_width()))` vẫn kẹp cứng nội dung theo `default_width` ngay cả khi người dùng kéo góc dưới phải rộng ra; đồng thời `ScrollArea::vertical().auto_shrink([true, true])` khiến kéo cao hơn nội dung để lại khoảng trống chết trên footer thay vì ghim footer đáy.
2. **Định danh cửa sổ (`win_id` / `backdrop` / `ScrollArea`) gắn cứng với `title`**:
   - Ở [custom.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L601) & [dòng 671](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L671), đổi `title` theo mode (như `"Export Image"` ↔ `"Print Image"`) làm mất vị trí, mất manual resize và nhảy re-center.
3. **Kẹt kích thước sau `clamp_dialog_rect` khi cửa sổ cha co rồi phóng to lại**:
   - Ở [custom.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L350-L364) và [dòng 556–563](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/custom.rs#L556-L563), nếu `manual_resized == true` mà cửa sổ OS thu nhỏ làm `clamp_dialog_rect` ghi đè `dstate.size`, thì khi cửa sổ OS phóng to lại nhánh `!dstate.manual_resized` bị bỏ qua khiến dialog bị kẹt ở kích thước nhỏ đã bị clamp.
4. **Thiếu `Key::Escape` & `dialog_rect` trả về ở L2**:
   - Chỉ `settings_dialog` xử lý `Esc`, `modal_dialog` / `modal_dialog_with_footer` chưa có.
   - `SettingsDialogResponse` và `ModalFooterOutcome` chưa trả `dialog_rect: Option<Rect>` từ `area_rect(win_id)`, làm mỗi app tự tra ID nội bộ hoặc fallback nhầm `ctx.content_rect()`.
5. **`color_picker_dialog` đứng ngoài `ManagedDialogSpec`**:
   - [color_picker.rs](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/dialogs/color_picker.rs#L186-L198) tự tạo `Window` cố định `344.0 pt`, không dùng `clamp_dialog_rect` / scroll fallback khi viewport rất nhỏ.
6. **Lặp toàn bộ logic Settings ở L3 (`settings_dialog.rs` & `ui_prefs.rs` × 3 app)**:
   - Ba app tự nhân bản `ViewerSettingsDraft` / `ManagerSettingsDraft` / `EditorSettingsDraft`, `draft_differs_from_live`, `commit_*_draft`, tab Appearance, Companion Apps, semantic emitter, và các constant width lệch nhau (`490.0` vs `510.0`).

#### 3.2 Lộ trình đồng bộ ưu tiên L1 → L2 (thay vì vá từng app)
- [ ] **L1 (`fw-protocol` + `fw-storage`) — Nguồn sự thật chung cho Config & Persistence**:
  - Đưa `ConfigThemeMode`, `ConfigFontChoice` (giữ serde alias cho Viewer legacy), `ConfigAntiAliasingMode`, `IoModeSetting`, `CommonAppearanceConfig` (kèm `sanitized()`) xuống `fw-protocol`.
  - Đưa `resolve_app_identity`, `resolve_app_config_path`, `load_sanitized_config`, `save_sanitized_config` xuống `fw-storage`.
- [ ] **L2 (`comp-egui-kit::dialogs`) — Sửa co giãn & chuẩn hoá Dialog Shell dùng chung**:
  - Tách `id_salt` ổn định khỏi `title` và hợp nhất tùy chọn `fixed_height: Option<f32>`, `tabs`, `resizable_stretch_body` trong `ManagedDialogSpec` / `modal_dialog_with_options` (Export/Print & Settings dùng chung một cơ chế co giãn + ghim footer đáy).
  - Sửa `ui.set_width(...)` để khi người dùng kéo mở rộng dialog vượt `default_width`, nội dung `setting_row` / `labeled_scrubber` / `dialog_footer` giãn mượt theo `ui.available_width()` (chỉ kẹp `min_width`, không khóa trần ở `default_width`).
  - Lưu `preferred_size` riêng khỏi kích thước bị `clamp_dialog_rect` tạm thời khi OS viewport thu nhỏ, để dialog tự phục hồi kích thước hợp lý khi OS viewport mở rộng lại.
  - Bổ sung `Key::Escape` chuẩn vào `modal_dialog*` (chỉ tiêu thụ khi không có child modal `Order::Tooltip` đang mở), và trả `dialog_rect: Option<Rect>` trong cả `SettingsDialogResponse` lẫn `ModalFooterOutcome`.
  - Bọc `color_picker_dialog` bằng `clamp_dialog_rect` + scroll fallback an toàn trên viewport hẹp.
- [ ] **L2 (`comp-egui-kit`) — Gom tầng Settings Shared Shell & Sections**:
  - Chuẩn hoá width Settings mặc định (`DEFAULT_SETTINGS_WIDTH = 500.0` hoặc `490.0` dùng chung ở L2 thay vì app tự truyền `490.0` / `510.0`).
  - Cung cấp `CommonUiPrefs` + generic `StagedSettingsDraft<P, C>` (quản lý `ctx.data` temp state, `is_dirty`, `Apply`/`OK`/`Cancel`/`Restore Default`, và `emit_settings_semantics` chuẩn hoá `settings-tab-{idx}` / `settings-btn-*` / `settings-dialog`).
  - Cung cấp `appearance_settings_section(...)` (dùng chung cho 3 app, có option bật/tắt Background color picker, Toolbar Icon Size, GPU Acceleration, và nhãn `AntiAliasingMode` thống nhất `"High Quality"`) và `companion_apps_section(...)`.
- [ ] **L3 (Viewer / Manager / Editor) — Chỉ giữ phần đặc thù domain**:
  - Mỗi app chỉ cấu hình danh sách tab/section riêng của mình (Tab 1 & Tab 3 domain-specific, danh sách Quick Actions riêng) và gọi thẳng helper L2.

---

### Yêu cầu 4: Truy Xung đột Phím tắt & Cơ chế UI/UX Bất thường / Vô dụng

#### 4.1 Xung đột & Lỗi Phím tắt đã kiểm tra
1. **Viewer bỏ qua `ctx.egui_wants_keyboard_input()`** ([viewer/main.rs L1549](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L1549)):
   - Trong khi Editor ([editor/main.rs L678](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/main.rs#L678)) và Manager ([manager/main.rs L484](file:///mnt/sdd-data/Projects/photon/crates/apps/image-manager/gui/src/main.rs#L484)) đều chặn shortcut khi đang focus ô nhập liệu, Viewer chỉ kiểm tra `if !ui_locked`.
   - Hậu quả: Gõ vào các ô `TextEdit`/`DragValue` trong sidebar (`Quick Edit` `Width`/`Height`/`Ratio`/`X`/`Y`, `OCR & Translate` params) vẫn kích hoạt phím tắt toàn cục (`1`, `0`, `s`, `d`, `m`, `r`, `h`, `v`, `a`, `e`, `f`, `t`, `q`, `i`, `n`, `+`, `-`, `←`, `→`, `Delete` đòi xoá tệp, `Ctrl+C` copy ảnh thay vì copy chữ, `Esc` thoát app).
2. **Sai lệch nhãn phím tắt ↔ hành vi thực tế trong Viewer**:
   - **View Modes**: [config.rs L629–631](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/protocol/src/config.rs#L629-L631) ghi `(1)`, `(2)`, `(3)`; [top_bar.rs L608,617,626](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/top_bar.rs#L608) ghi `S`, `D`, `M`; thực tế `main.rs` gán `S`/`D`/`M` cho View Mode, **`1` (`Key::Num1`) lại là `SetActualSize`**, còn `2`, `3` không có tác dụng.
   - **Rotate vs Reset**: [config.rs L625–626](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/protocol/src/config.rs#L625-L626) ghi `Rotate Left (L)` & `Rotate Right (R)`, nhưng [viewer/main.rs L1594–1611](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L1594-L1611) gán **`R` (không modifier) cho `ResetView`**, còn xoay trái/phải là `[` / `Ctrl+L` và `]` / `Ctrl+R`.
   - **Actual Size vs Fit**: [config.rs L616](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/protocol/src/config.rs#L616) ghi `Actual Size (1:1 / Ctrl+0)`, nhưng `main.rs` gán `1` cho `SetActualSize` và `0` (kể cả `Ctrl+0`) cho `ResetView`.
   - **Flip Vertical (`Shift+H` vs `V`)**: [config.rs L620](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/protocol/src/config.rs#L620) ghi `Flip Vertical (Shift+H)`, nhưng `main.rs` gán `V` cho `FlipVertical`, còn `H` **thiếu `!shift`** nên bấm `Shift+H` lại thành **`FlipHorizontal`**.
3. **Thiếu kiểm tra `!shift` / `!alt` & `Plus` vs `Equals` & `Esc`**:
   - Viewer thiếu `!shift` / `!alt` trên nhiều phím đơn (`H`, `V`, `A`, `E`, `F`, `T`, `Q`, `I`, `N`, `Delete`, `Num1`, `Num0`, `ArrowLeft/Right`).
   - Editor ([editor/main.rs L685–756](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/main.rs#L685-L756)) thiếu `!shift` / `!alt` trên nhiều phím đơn và phím `Ctrl+*`; phím zoom `+` ([dòng 749](file:///mnt/sdd-data/Projects/photon/crates/apps/image-editor/gui/src/main.rs#L749)) chỉ bắt `Key::Plus`, không bắt `Key::Equals` như Viewer.
   - Viewer gán `Esc` ([dòng 1685](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L1685)) để thoát app ngay (khác Manager & Editor); nếu đang mở panel/Crop thì `Esc` vẫn thoát app thay vì hủy thao tác/đóng panel.
   - Manager ([manager/main.rs L484–497](file:///mnt/sdd-data/Projects/photon/crates/apps/image-manager/gui/src/main.rs#L484-L497)) thiếu `self.shortcuts_modal_open` trong điều kiện khóa shortcut nền.

#### 4.2 Ô nhập liệu / Cơ chế UX bất thường hoặc vô dụng đã kiểm tra
1. **Ô nhập liệu `X / Y` (`crop_xy_row`) có đổi chuột nhưng vô tác dụng** ([quick_edit_panel.rs L874–935](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/quick_edit_panel.rs#L874-L935)):
   - Khi khung crop mặc định là toàn ảnh (`width = 1.0`, `height = 1.0`) hoặc khi `source == None`, `max_x = 0.0` và `max_y = 0.0`.
   - `DragValue::new(&mut x_px).range(0.0..=0.0)` và `y_px` vẫn giữ tương tác (đổi con trỏ chuột khi hover/click, cho kéo/gõ số) rồi kẹp về `0`, không làm thay đổi gì. Cần `add_enabled(max_x > 0.0, ...)` / `add_enabled(max_y > 0.0, ...)` (hoặc có chỉ báo rõ ràng).
2. **`crop_binding` bị khởi tạo lại mới mỗi frame** ([quick_edit_panel.rs L463–474, L836–842](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/quick_edit_panel.rs#L463-L474)):
   - `crop_binding(&draft.crop, source)` gọi `SizeBinding::new(w, h)` mỗi frame → trong tab **Crop**, mọi thay đổi về **khóa (`Width`/`Height`/`Ratio`)**, **đơn vị (`px`/`cm`/`in`…)**, hay **text `Ratio` đang gõ (`16:9`)** đều bị reset mất trắng ở frame ngay sau đó.
3. **`SizeBinding` (`comp-egui-kit/src/size_binding.rs`) — Khóa mặc định ngược & Mất text đang gõ** ([size_binding.rs L129–138, L460–537](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/size_binding.rs#L460-L537)):
   - `SizeLocks::default()` khóa `Width + Ratio`, chỉ chừa `Height` sửa được (lệch kỳ vọng phổ thông là sửa `Width` hoặc khóa `Ratio` cho sửa cả `Width` lẫn `Height`); đồng thời dùng `.interactive(false)` giữ nguyên khung giống ô gõ được thay vì style disabled tường minh.
   - `unit_row` dựng lại `text_buf` từ `shown` mỗi frame nên không giữ được text đang gõ dở (`""`, `"10."`) khi dùng đơn vị thập phân (`in`/`cm`/`mm`).
4. **Các điểm vô dụng / bất nhất UX khác**:
   - Checkbox `"Include Color & Light adjustments"` trong `export_dialog.rs` bật mặc định nhưng gửi `color: None` (liên quan **T2**).
   - `region_panel.rs` còn dùng `ui.checkbox(...)` ([dòng 301–394](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L301-L394)) thay vì `setting_toggle_row`/`toggle_switch`.

#### 4.3 Đầu việc sửa lỗi cần đưa vào kế hoạch
- [ ] **Viewer & 3 App Shortcut Hygiene**:
  - Thêm `ctx.egui_wants_keyboard_input()` vào điều kiện chặn shortcut của Viewer (`viewer/main.rs`), thêm `self.shortcuts_modal_open` vào guard của Manager (`manager/main.rs`).
  - Rà soát & thống nhất bảng phím tắt duy nhất (trùng khớp 100% giữa `main.rs`, `top_bar.rs`, `config.rs`, `Shortcuts` modal) — xử lý các xung đột `1/2/3` vs `S/D/M`, `R` vs `Ctrl+R`/`Shift+R`, `Shift+H` vs `V`, `Ctrl+0` vs `0`.
  - Bổ sung kiểm tra `!shift` / `!alt` đầy đủ cho phím đơn; bổ sung `Key::Equals || Key::Plus` trong Editor; xem xét lại hành vi `Esc` thoát app của Viewer (tối thiểu đóng panel/hủy Crop trước khi quit, hoặc không quit bằng `Esc` đơn).
- [ ] **Sửa triệt để `SizeBinding` (L2) & `Quick Edit` Crop/Resize (L3)**:
  - Lưu `SizeBinding` trực tiếp trong `CropDraft` (không gọi `crop_binding` tạo mới mỗi frame), chỉ reset khi đổi ảnh hoặc bấm `Reset Crop`.
  - Vô hiệu hoá rõ ràng (`add_enabled(max_x > 0.0, ...)` / `add_enabled(max_y > 0.0, ...)`) cho ô `X` / `Y` trong `crop_xy_row` khi khung crop đang chiếm hết chiều rộng/cao ảnh hoặc chưa có ảnh.
  - Sửa `SizeBinding` ở L2: lưu `edit_buf` tạm cho text đang gõ dở (chỉ sync lại khi mất focus hoặc đổi giá trị từ ngoài), hiển thị rõ trạng thái disabled cho ô bị khóa, và xem xét đổi lock mặc định (`Width` mở hoặc mô hình Ratio-lock chuẩn cho phép sửa cả `Width` và `Height`).

---

### Yêu cầu 5: Sửa Lỗi, Chuẩn hóa Nguyên tắc & Giảm Mô tả Thừa cho Giao diện OCR & Translate

#### 5.1 Kết quả kiểm tra hiện trạng (chỉ đọc)
1. **Lỗi logic & state nghiêm trọng**:
   - **Floating panel đánh rơi toàn bộ chỉnh sửa** ([viewer/main.rs L2488–2498](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L2488-L2498)): Nhánh floating clone `self.region_draft` và `self.region_params` thành biến cục bộ rồi gọi `render_region_panel` (không ghi ngược lại `self`) → mọi thay đổi ngôn ngữ / options / plugin params khi panel nổi đều bị mất ngay frame sau, đồng thời thiếu `SemanticCollector` tracking (`render_region_panel` vs `render_region_panel_tracked`).
   - **Nút `"Run"` trong `plugin_catalog_row` bị chết** ([region_panel.rs L198–203](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L198-L203)): Không đọc `PluginCatalogRowOutcome::run_clicked`, bấm nút không làm gì.
   - **Bỏ qua `preferred_plugin`** ([region_panel.rs L365–366](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L365-L366)): Luôn lấy `catalog.plugins.iter().find(|p| p.available)` đầu tiên; đồng thời chỉnh `ctx.params` không đánh dấu `dirty` cho nút `Apply`.
   - **Lặp kết quả OCR 2 lần** ([region_panel.rs L540–565](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L540-L565)): `plugin_result_card` đã render toàn bộ `lines` (gồm `ocr_blocks` + `translations`), ngay bên dưới lại mở thêm `ScrollArea` in lặp lại toàn bộ `result.ocr_blocks`.
   - **Hiện nhầm empty hint khi `Queued`** ([region_panel.rs L483](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L483)): Chỉ loại trừ `Running`, không loại trừ `Queued`.
   - **Trùng code `render_tools_card` vs `render_tools_card_tracked`**: Hai hàm trùng lặp trong cùng `region_panel.rs`, bản untracked thiếu `.min_size(available_width)`.

2. **Vi phạm Luật Thiết kế UI (`AGENTS.md` §4 & `comp-egui-kit`)**:
   - **Double Card Chrome (Card lồng trong Card)**: Panel đã nằm trong `sidebar_panel` / `floating_panel` (vốn đã là `Card` `bg_surface` + border + padding), nhưng `region_panel.rs` lại bọc thêm 3 [`card(...)`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L66-L77) `bg_surface` + stroke `1.0` + margin `8` ở bên trong → viền kép và lãng phí chiều ngang sidebar.
   - **Bỏ qua `comp_egui_kit::plugin_ui::param_control`** ([plugin_ui.rs L112](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/plugin_ui.rs#L112)): `render_param` ([region_panel.rs L379–434](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L379-L434)) tự viết lại thô bằng `ui.horizontal`, `ui.checkbox`, `DragValue`, `text_edit_singleline` thay vì tái sử dụng L2.
   - **Sai control theo Luật #1 & #3**:
     - `TOOL_KINDS` (3 lựa chọn ngang cấp) dùng 3 `egui::Button::new` xếp dọc thô thay vì `segmented_control_sized` (hoặc `comp_egui_kit::button`).
     - `Source` / `Target` ([dòng 267–272](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L267-L272)) nhét chung 1 hàng `ui.horizontal` không theo `setting_row` 2 cột.
     - `ocr-translate-live` (3 lựa chọn) dùng `ComboBox` trần không bọc `setting_row` và nhãn trong menu (`"auto"`, `"always"`, `"never"`) lệch với nhãn hiển thị (`"Live: auto"`, `"Live: on release"`).
     - `Show OCR`, `Show translation`, `Fit text to box` ([dòng 298–331](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L298-L331)) dùng `ui.checkbox` thay vì `setting_toggle_row` + `toggle_switch`, và trộn toggle tức thì với staged draft `Apply`/`Reset`.
     - `Apply` / `Reset` dùng `egui::Button::new` thô thay vì `comp_egui_kit::button(..., ButtonVariant::Primary / Secondary, ...)`.
   - **`plugin_catalog_row` bị tràn/cắt chữ trên sidebar hẹp** ([plugin_ui.rs L245–295](file:///mnt/sdd-data/Projects/photon/crates/components/comp-egui-kit/src/plugin_ui.rs#L245-L295)): Không dùng `truncated_label` trong khung `36pt`.

3. **Mô tả thừa & rườm rà kỹ thuật**:
   - Liệt kê chi tiết `entry.id` + `v0.1.0` + `operations` + badge `"Compatible"` + nút `"Run"` (chết) ngay trong panel chính.
   - Các câu trạng thái/hướng dẫn dài mang chi tiết nội bộ lên UI: `"Plugins are discovered on first use."`, `"No region plugin installed. Set PHOTON_PLUGIN_DIRS or install one under ~/.local/share/photon/plugins."`, `"Drag a region on the image after picking a tool."`, `"Waiting for the plugin"` + `"Working…"`, `"conf 95% · ja"`, `"auto → vi · hidden"`.

#### 5.2 Đầu việc điều chỉnh cần đưa vào kế hoạch
- [ ] **Sửa lỗi state & floating panel**:
  - Cho nhánh floating ở [viewer/main.rs L2488–2498](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/main.rs#L2488-L2498) dùng trực tiếp `&mut self.region_draft`, `&mut self.region_params` và gọi hàm tracked duy nhất (hợp nhất `render_region_panel` và `render_region_panel_tracked`, bỏ bản trùng).
  - Xoá vòng lặp `ScrollArea` in trùng `ocr_blocks` ở [dòng 557–565](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/region_panel.rs#L557-L565); sửa điều kiện hint để loại cả `Queued`; ưu tiên chọn `preferred_plugin` khi render params & hỗ trợ nút/trạng thái lưu params rõ ràng.
- [ ] **Chuẩn hoá theo Luật UI `comp-egui-kit`**:
  - Gỡ bỏ `card(...)` lồng bên trong `sidebar_panel`/`floating_panel`, phân nhóm bằng `section_heading` + `ui.separator()` gọn gàng (tái dùng không gian chiều ngang).
  - Chuyển `TOOL_KINDS` sang `segmented_control_sized` (`OCR | Translate | Both`) với `DesignTokens::CONTROL_HEIGHT`.
  - Chuyển `Source`, `Target`, `Live Preview` (3 lựa chọn -> `segmented_control_sized` trong `setting_row`), `Show OCR`, `Show translation`, `Fit text to box` sang `setting_row` / `setting_toggle_row` + `toggle_switch`; tách rõ nhóm **Display** (tác dụng ngay) khỏi nhóm **Options** (staged `Apply`/`Reset` dùng `comp_egui_kit::button`).
  - Thay `render_param` tự viết bằng `comp_egui_kit::plugin_ui::param_control` (nâng cấp `Int`/`Float` trong `plugin_ui.rs` nếu cần validate/scrubber).
  - Sửa `plugin_catalog_row` / `plugin_result_card` ở L2: dùng `truncated_label`, bỏ nút `"Run"` chết (hoặc nối chức năng chọn `preferred_plugin`), và cho `plugin_result_card` tự cuộn gọn trong `ScrollArea` thay vì tràn dài.
- [ ] **Tinh gọn copy & mô tả thừa**:
  - Rút gọn catalog thành 1 dòng `Engine` selector (`ComboBox` hoặc trạng thái gọn 1 dòng `"No plugin"` + tooltip hướng dẫn `PHOTON_PLUGIN_DIRS`), bỏ in `plugin.id` / version / operations dài dòng ở giao diện chính.
  - Rút gọn trạng thái rỗng/tiến trình/kết quả: dùng 1 dòng ngắn gọn (ví dụ `"Select tool and drag on image"`), bỏ `"Working…"` trùng dưới spinner khi đã có `stage`/`message`, thu gọn detail kết quả (`95% · ja` hoặc ẩn detail phụ vào tooltip).

---

### Yêu cầu 6: Thêm Nút `Apply` & `Reset` cho Cửa sổ Light and Color trong Viewer

#### 6.1 Kết quả kiểm tra hiện trạng (chỉ đọc)
1. **Trong [color_panel.rs](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/color_panel.rs#L12-L49)**:
   - Hiện chỉ có **1 nút `Reset`** (`"btn-color-reset"`) ở góc trên phải cùng dòng `"Session preview only · never saved"`.
   - Cả 8 thanh kéo (`Exposure`, `Brightness`, `Contrast`, `Highlights`, `Shadows`, `Saturation`, `Warmth`, `Tint`) ghi thẳng vào `self.color_params` trong `viewer-gui` (tăng `self.color_revision`), hoàn toàn **không đi qua `viewer-core`** (`AppCore` / journal) và **không có nút `Apply`**.
2. **Mối liên hệ với `viewer-core` và nợ T2**:
   - [`ViewerEditRequest`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/protocol/src/edit.rs#L213-L219) và [`viewer-core/src/edit.rs`](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/core/src/edit.rs#L186-L236) **đã có sẵn** `ViewerColorAdjust`, `requested_color`, `color_params_of`, và `ColorAdjustLut::from_params` để nướng màu vào ảnh.
   - Tuy nhiên, mọi call site GUI ([export_dialog.rs L126](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/export_dialog.rs#L126), [quick_edit_panel.rs L383, L558, L700](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/gui/src/components/quick_edit_panel.rs#L383)) đang gán cứng `color: None`, khiến `Color & Light` không được bảo toàn khi `Apply` Quick Edit, `Save Changes`, `Export` hoặc `Print` (chính là nợ **T2** trong `technical-debt-and-remaining-work.md`).

#### 6.2 Thiết kế & Đầu việc cần đưa vào kế hoạch (Cơ chế Apply chung: Sao lưu `.bak` → Thế file gốc → Reload ảnh)
- [ ] **UI trong `color_panel.rs`**:
  - Giữ **live preview** tức thì trên canvas khi kéo 8 scrubber (`ColorAdjustLut` tại `canvas_stage`).
  - Thêm nút **`Apply`** (`ButtonVariant::Primary`, `Icon::Check`, semantic `"btn-color-apply"`) cạnh **`Reset`** (`ButtonVariant::Secondary`, semantic `"btn-color-reset"`):
    - `Apply` chỉ enable khi `!params.is_identity()`, `LoadStatus::Ready`, không phải virtual entry (`.cbz`/`.zip`/`.pdf`), và file thuộc định dạng raster hỗ trợ ghi in-place (hiển thị tooltip giải thích lý do khi bị disable, giống `Save Changes` ở `quick_edit_panel.rs`).
    - `Reset` đưa cả 8 thông số về `0` (identity) và tăng `color_revision` để huỷ preview.
  - Cập nhật dòng chú thích `"Session preview only · never saved"` cho khớp cơ chế mới (ví dụ `"Preview · Apply writes .bak & updates file"`).
- [ ] **Hợp nhất cơ chế `save_edited_in_place` ở `viewer-protocol` / `viewer-core` (dùng chung cho Color & Light + Quick Edit + T2)**:
  - Mở rộng `save_edited_in_place` ([viewer-core/src/edit.rs L387–420](file:///mnt/sdd-data/Projects/photon/crates/apps/image-viewer/core/src/edit.rs#L387-L420), hiện đang hardcode `include_color_adjust: false, color: None`) nhận thêm `color: Option<&ColorAdjustParams>` (và bổ sung vào `SaveEditedInPlace { color: Option<ViewerColorAdjust> }` hoặc command chuyên biệt `ApplyColorInPlace`).
  - Luồng thực thi 3 bước chuẩn trong `viewer-core`:
    1. **Sao lưu**: tạo `<path>.bak` nếu chưa tồn tại (bảo toàn bản gốc ban đầu qua nhiều lần apply).
    2. **Apply thế file gốc**: `render_edited` (áp dụng cả `ColorAdjustLut::from_params` nếu có) → encode → `write_export_file(path, &bytes)` nguyên tử.
    3. **Reload ảnh đang xem**: reset các state đã nướng (`color_params` về identity trên GUI khi command hoàn tất, hoặc xoá `edit.stack`/`rotation`/`flip` nếu dùng chung) và gọi `self.schedule_decode(&entry)` để nạp lại ảnh mới từ đĩa; ghi đầy đủ vào journal/replay (`0 divergence`).
  - Đồng bộ nối `ViewerColorAdjust` thật vào `export_dialog.rs` & `quick_edit_panel.rs` (thay cho `color: None`, giải quyết **T2** Phương án A) kèm test round-trip.

---

## 5. Tiêu chí kiểm chứng & Cập nhật Tài liệu / Spec
1. `python3 scripts/check_deps.py` PASS (đảm bảo ranh giới `L3 → L2 → L1`, không lộ dependency GUI/decoder vào L1/core/cli).
2. `just check` (`fmt`, `clippy --all-targets -- -D warnings`, `cargo test --workspace`) PASS.
3. Kiểm chứng `ui-tree`, screenshot & các script `verify_*.py` cho cả 3 app sau khi hợp nhất `dialog_rect` / semantic IDs / labels / export / OCR / Color & Light.
4. **Cập nhật document & spec**: cập nhật `docs/{COMPONENTS,CLI,CONFIG,ARCHITECTURE,STATE,TEST-REPORT,WALKTHROUGH,HANDOFF}.md` và `AGENTS.md` khớp 100% với contract/API/UI thực tế.

---

## 6. Quyết định đã chốt (2026-12-01)
1. **`ConfigFontChoice`**: giữ alias serde cho các variant cũ của Viewer khi gom vào `fw-protocol` để tương thích ngược `config.json`.
2. **Đồng bộ Settings giữa 3 app**: **Đã chốt đồng bộ đầy đủ** — bổ sung `GPU Acceleration` + `Min Window Size` cho Editor Settings, `Pin` priority + `Spring` + `OrganizerHeight::Fill` cho Manager Quick Actions, `Spring` + `OrganizerHeight::Fill` cho Editor Quick Actions, và `FontChoice::CustomFile` UI cho cả 3 app.
3. **Thứ tự thực hiện**: sửa nền L2 (`comp-egui-kit` / `comp-egui-viewport`) + `T4` (`window_focus`) cùng các lỗi L3 (Yêu cầu 1–6) trước, rồi đồng bộ promote L2/L1 (`CommonUiPrefs`, `VolumeIoGate`, `ThumbKey`, `fw-protocol`/`fw-storage`/`fw-cli`).
