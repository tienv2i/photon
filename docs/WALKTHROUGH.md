# Nhật ký Triển khai Dự án (`WALKTHROUGH.md`)

Nhật ký từng **Phase** của workspace `photon` (Photon Image Suite). Chỉ giữ **≤ 2 phase gần nhất**;
phase cũ được tự động chuyển sang [`archive/walkthrough-archive.md`](archive/walkthrough-archive.md)
bằng `python3 scripts/archive_walkthrough.py` (ngưỡng mặc định `220` dòng).

- Lịch sử đầy đủ: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)
- Trạng thái hiện tại: [`STATE.md`](STATE.md) · Số liệu kiểm thử: [`TEST-REPORT.md`](TEST-REPORT.md) · Việc đang dở: [`HANDOFF.md`](HANDOFF.md)

---

- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)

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
