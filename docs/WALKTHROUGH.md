# Nhật ký Triển khai Dự án (`WALKTHROUGH.md`)

Nhật ký từng **Phase** của workspace `photon` (Photon Image Suite). Chỉ giữ **≤ 2 phase gần nhất**;
phase cũ được tự động chuyển sang [`archive/walkthrough-archive.md`](archive/walkthrough-archive.md)
bằng `python3 scripts/archive_walkthrough.py` (ngưỡng mặc định `220` dòng).

- Lịch sử đầy đủ: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)
- Trạng thái hiện tại: [`STATE.md`](STATE.md) · Số liệu kiểm thử: [`TEST-REPORT.md`](TEST-REPORT.md) · Việc đang dở: [`HANDOFF.md`](HANDOFF.md)

---

- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)

## Editor Select xuyên layer, Path Select và sidebar hai hàng (`0.1.9-dev`)

- `Select (V)` là công cụ mặc định cho click, kéo, marquee và nudge object. Free Transform mở trực tiếp khi click nút Transform và cập nhật preview trên canvas.
- `Path Select (Shift+P)` chọn anchor và tay nắm Bézier xuyên Vector Layer. Kéo nhiều node gộp một bước Undo. Lần đầu chỉnh node trên shape chuyển shape thành path.
- Sidebar mặc định có hai hàng. Kéo từng tab để đổi chỗ, chuyển hàng hoặc tách nhóm ở mép.
- `just check`, build dev Editor và E2E Phase 9 đã qua. GUI smoke dùng `ui-tree` và screenshot Dark/Light. Kiểm tra kéo chuột thật vẫn là `[manual]`.

## Phase 10.10 — Editor Object Select, Multi-object Selection & Align/Distribute (`0.1.9-dev`)

- **Ngày**: 2026-12-04 · **Nhánh**: `main`
- **Hành vi tại mốc này**: `Move (V)` tách khỏi object select; `Object Select (A)` + `Path/Node Select (Shift+A)` chung flyout; multi-select trong 1 Vector layer (click/Shift/Ctrl/Alt, marquee, bbox nhóm, batch delete/nudge); lệnh core object-level + CLI; Tool Options, Select menu, Properties group summary; icon `Icon::ObjectSelect`.
- **Kiểm chứng**: `just check`, build editor, `verify_phase9_editor.py`, `verify_editor_object_select.py` (3 screenshot + pixel-diff + OCR) PASS. `[manual]` thao tác chuột thật trên WM.

---

## Phase 10.9 — Editor Shape Flyout, Object/Node Select & Dynamic Tabbed Right Dock (`0.1.8-dev`)

- **Ngày**: 2026-12-04 · **Nhánh**: `main` (5 commit riêng theo milestone)
- **Mục tiêu**: Theo [`docs/plans/editor-tools-select-and-dock-plan.md`](plans/editor-tools-select-and-dock-plan.md): shape rail có icon riêng từng loại, tách rõ `Object Select` vs `Node Select`, thay dock 2 slot cố định bằng dock tab động có context menu & kéo-thả.
- **Kết quả chính**:
  1. **Milestone A** — 5 SVG icon shape mới trong `comp-egui-kit`, rail `Shape` flyout (right-click/hold) + `Shift+U`, nhãn tab/tool options động theo loại hình.
  2. **Milestone B** — `Move (V)` chọn object (thân shape + 8 handle + smart handle, double-click → `A`), `Node Select (A)` sửa Bézier (`Shift+Click` thêm anchor, `Alt+Click` Corner↔Smooth, `Esc` → `V`); dùng chung helper hit-test/drag, `canvas_stage` chặn `MoveLayerDragState` khi trúng object.
  3. **Milestone C1** — `DockTabGroup`/`TabbedSidebarDockState` (migration từ `SidebarDockState`), 4 panel độc lập, `+` add-tab, context menu tab (Move/Split/Float/Close), `Properties` tách khỏi `Tool Options`, menu `Window` toggle/reset.
  4. **Milestone C2** — Tab DnD trong `sidebar.rs`: `TabDragPayload` + `SidebarTabDrop::{Insert,SplitBefore,SplitAfter}`, ghost badge theo con trỏ, vạch dọc vị trí chèn, vạch ngang 3px mép nhóm; nhãn tab rút gọn `…` khi header hẹp; state xử lý visual insert slot & chỉ số split trước khi rút tab; Editor áp dụng drop vào dock state.
  5. **Milestone C3 (audit-fix)** — Đối chiếu plan/code: `+` chỉ hiện khi còn panel đóng (dock và floating); `Float Tab` tách đúng tab thành group nổi (group 1 tab thì toggle); `Properties` context-sensitive (Vector/Text/Adjustment/Raster/Group); `split_tab_to_new_group` cho phép tab đơn khi đổi slot; `archive_walkthrough.py` so sánh `major.minor`.
- **Kiểm chứng**: `just check` **PASS**, `just build editor --with-headless` **PASS**, `python3 scripts/verify_phase9_editor.py` **PASS** (`idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`); unit test L2 (`tab_drag_reports_insert_and_split_drop_zones`, index semantics) + `editor-gui`/`editor-core` PASS. **Kiểm chứng thị giác tự động** (`artifacts/visual_editor_01..06_*.png` + OCR/pixel-diff): header đổi biểu tượng `Float` → `+` khi đóng tab `History`; `Properties` đổi nội dung theo layer `Adjustment` / `Raster` / `Text` (OCR thấy `64 px`, `Center/Right`, `B I`, `Title`, `640 × 480`). `[manual]` chưa thử kéo/thả bằng chuột thật & shape flyout trên WM.
- **Tài liệu**: `docs/{COMPONENTS,STATE,HANDOFF,WALKTHROUGH}.md` đồng bộ API dock/DnD và trạng thái.

---

---

---
