# Kế hoạch — Object Select, Multi-object Selection & Object Align/Distribute

- **Trạng thái**: ✅ Đã triển khai & kiểm chứng (2026-12-04, `0.1.9-dev`)
- **Phạm vi**: `editor-protocol`, `editor-core`, `editor-cli`, `editor-gui`, `comp-egui-kit`
- **Mục tiêu**: Tách `Move` (layer) khỏi `Object Select` (VectorItem), cho phép chọn nhiều object trong cùng Vector layer và căn chỉnh/phân bổ chúng bằng lệnh core riêng.

## 1. Quyết định UX

- `Move (V)`: chỉ kéo layer / selection / mask. Không còn hit-test vector item.
- `Object Select (A)`: chọn/sửa `VectorItem`, nằm chung flyout `grp-select` với `Path / Node Select`.
- `Path / Node Select (Shift+A)`: anchor/Bézier; `Esc` quay về `Object Select`.
- `Object Select`: click thay thế, `Shift/Ctrl+Click` thêm/bớt, `Alt+Click` bớt, drag vùng trống = marquee, double-click → `Path Select`, `Esc` bỏ chọn, `Delete` xoá tất cả, `Ctrl+Shift+A` chọn tất cả, mũi tên nudge 1/10 px.
- Multi-select giới hạn trong active Vector layer; selection là ephemeral, clear khi đổi document/layer/tool.

## 2. Giao diện & lệnh

- Tool Options `Object Select`: segmented `[New | Add | Sub]`, reference `[Auto | Canvas | Selection | Key Object]`, 6 Align, 2 Spacing + Gap, Select All/Deselect.
- `Properties`: multi-selection → `N objects` + union bounds; single selection → Shape Properties như cũ.
- Menu `Select`: Object Select, Path/Node Select, Select All Objects, Deselect Objects.
- Protocol: `EditorTool::ObjectSelect`, `ObjectAlignReference`, `TransformVectorItems`, `AlignVectorItems`, `DistributeVectorItems`, `DistributeVectorItemSpacing`, `DeleteVectorItems`.
- CLI: `set-tool object-select`, `add-vector-item --json --layer`, `object-align`, `object-distribute`.

## 3. Kiểm chứng

- `just check` 4/4, `just build editor --with-headless`, `verify_phase9_editor.py` PASS.
- `python3 scripts/verify_editor_object_select.py`: GUI sandbox tạo 3 rect, bật Object Select, Select All, Align Top, Deselect — screenshot + pixel-diff + OCR (`artifacts/visual_object_select_*.png`).
- Unit: core align/distribute/transform/delete 1 undo; GUI selection helpers. `[manual]`: marquee/resize group bằng chuột thật trên WM.
