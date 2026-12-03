# Nhật ký Triển khai Dự án (`WALKTHROUGH.md`)

Nhật ký từng **Phase** của workspace `photon` (Photon Image Suite). Chỉ giữ **≤ 2 phase gần nhất**;
phase cũ được tự động chuyển sang [`archive/walkthrough-archive.md`](archive/walkthrough-archive.md)
bằng `python3 scripts/archive_walkthrough.py` (ngưỡng mặc định `220` dòng).

- Lịch sử đầy đủ: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)
- Trạng thái hiện tại: [`STATE.md`](STATE.md) · Số liệu kiểm thử: [`TEST-REPORT.md`](TEST-REPORT.md) · Việc đang dở: [`HANDOFF.md`](HANDOFF.md)

---

- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)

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

## Phase 10.6 — Editor Masked Layer chuẩn Photoshop, Layer/Tab Context Menus & Rename Tab/File/Layer (`0.1.7-dev`)

- **Ngày**: 2026-12-03 · **Nhánh**: `main`
- **Mục tiêu**: Hoàn thiện cơ chế Masked Layer chuẩn Photoshop (focus `Pixels`/`Mask`, `Reveal/Hide All & Selection`, `Link/Unlink`, `Apply`, `Invert`, `Transfer` 0-byte CoW, `Solo`/`Rubylith`), menu chuột phải 3 ngữ cảnh trên Layers Panel + Tab Bar context menu + đổi tên Tab/File/Layer (`F2`).
- **Kết quả chính**:
  1. **Protocol & Core (`editor-protocol`, `editor-core`, `editor-host`)**: Thêm `LayerMaskMode`, `LayerEditTarget`, `AddLayerWithOptions`, `AddLayerMask { mode }`, `ApplyLayerMask` (CoW `TilePixelDelta` + gỡ mask 1 bước Undo), `InvertLayerMask`, `SetLayerMaskLinked`, `MoveLayerMask` (gesture coalescing), `SetLayerEditTarget`, `LoadSelectionFromMask`, `TransferLayerMask`, `SoloLayerVisibility`, `RenameDocument`, `RenameDocumentFile`; `FillSelection`/`ClearSelectionPixels` hỗ trợ target `Mask`; `TiledMask::render_thumbnail` (`48×48` lazy) và `sample_canvas_preview_rgba` (Solo/Rubylith); chặn clip layer đáy (`cannot_clip_bottom_layer`).
  2. **CLI (`editor-cli`)**: Nối đủ 12 lệnh mới vào `photon-image-editorctl` và tự động hỗ trợ qua MCP `editor_dispatch`.
  3. **GUI (`editor-gui`)**:
     - Layers Panel chuẩn `[Eye] [Layer Thumb] [Link] [Mask Thumb] [Name] [Lock]`, viền focus `Pixels`/`Mask`, dấu `X` đỏ khi disable mask, thụt lề `↳` + gạch chân clip-base, `Shift+Click` chọn dải, `Alt+Click` mắt Solo / seam clipping / mask Solo, `Ctrl+Click` Layer/Mask thumb nạp selection, kéo-thả mask (`Alt+Drag` copy), nút `Add Mask` không xóa nhầm mask; sửa lỗi `.interact(Sense::click())` đè click widget con trong dòng Layer/Background.
     - Menu chuột phải 3 ngữ cảnh (`Layer` + `PluginContextTarget::EditorLayer`, `Mask`, `Background`), Top Bar `Layer > New ▸` / `Layer Mask ▸` / `Arrange ▸`, modal `New Layer…` (`Ctrl+Shift+N`), phím tắt `Ctrl+Shift+Alt+N`, `Ctrl+I` (đảo mask), `\` (Rubylith), `F2` (Rename Layer, auto-focus).
     - Tab Bar context menu (trên toàn bộ tab + vùng trống tab bar): `Rename Tab…` (double-click), `Rename File…`, `Copy Path`, `Close`, `Close Others`, `Close to the Right`, `Close All`, đồng bộ lên `File` menu.
     - Canvas hiển thị cached Mask Solo / Rubylith (`0` idle GPU uploads) và Move Tool di chuyển riêng mask khi Unlinked + focus Mask.
- **Kiểm chứng**: `[auto]` — `just check` **PASS 4/4** (**54 suites / 361 passed / 0 failed**), `just build editor --with-headless` + `python3 scripts/verify_phase9_editor.py` **PASS 3/3** (`sparse_16k_empty_bytes = 0`, `journal_divergences = 0`, `idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`, `open_4k_ms = 33.5 ms`).
