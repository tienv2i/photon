# Kế hoạch Bộ Công cụ Vẽ Shape & Đường cong (Bézier / Pen) cho Photon Editor

- **Trạng thái**: ✅ Đã triển khai hoàn tất (2026-12-04, `0.1.9-dev` — Shape Flyout, Pen/Bézier + Snap + Double-Click Close + Live Border Size, PathSelect + 8 thao tác Node + Scale/Rotate nhóm node, Booleans, Path Properties, và tự flatten trên Raster layer).
- **Ngày lập**: 2026-12-03
- **Phạm vi**: `crates/apps/image-editor/{protocol,core,cli,gui}` (`L3`)
- **Phụ thuộc thiết kế**: Kết hợp chặt chẽ với [`editor-layer-types-plan.md`](editor-layer-types-plan.md) (`LayerKind::Vector`)
- **Mục tiêu cốt lõi**: Mở khoá công cụ `EditorTool::Shape` (`U`) hiện đang bị disable và bổ sung bộ công cụ vẽ **Đường cong / Pen (`P`)** + **Chỉnh sửa Node (`A`)** chuẩn Photoshop/Illustrator, hỗ trợ 3 chế độ đầu ra (`Shape` vector / `Path` / `Pixels`), `0%` GUI deps trong `editor-core`, và deterministic `0` divergences trên `editor-headless`.

---

## 1. Hiện trạng Mã nguồn (Đã kiểm chứng)

| Thành phần | Trạng thái hiện tại | Vị trí mã nguồn |
|---|---|---|
| `EditorTool::Shape` (`U`) | Đã khai báo trong enum & đặt ở `grp-shape` trên `tool_rail.rs`, nhưng `is_implemented_phase9()` trả `false` (`Post-Phase 9`) | [`editor-protocol/src/lib.rs`](../../crates/apps/image-editor/protocol/src/lib.rs#L145-L186), [`tool_rail.rs`](../../crates/apps/image-editor/gui/src/components/tool_rail.rs#L71-L74) |
| Công cụ Pen / Path / Direct Select | **Chưa có** trong `EditorTool` và `TOOL_GROUPS` | [`editor-protocol/src/lib.rs`](../../crates/apps/image-editor/protocol/src/lib.rs#L128-L146) |
| Hạ tầng Polygon/Snap tương tác | Đã có `SelectionDragState::{Create, PolyLasso, MagneticLasso}`, `snap_angle_45`, `compute_layer_snap`, `Space+Drag` dời gốc khi vẽ | [`canvas_stage.rs`](../../crates/apps/image-editor/gui/src/components/canvas_stage.rs#L97-L169) |

---

## 2. Danh mục Công cụ & Chế độ Hoạt động

### 2.1 Nhóm Shape Tools (`U`, `Shift+U` chuyển qua lại trong `grp-shape`)
1. **Rectangle (`Rect`)**: Vẽ hình chữ nhật, hỗ trợ **Corner Radius** (`radius_px` đồng nhất hoặc 4 góc độc lập `[tl, tr, br, bl]`).
2. **Ellipse (`Ellipse`)**: Vẽ elip / hình tròn (`Shift` khoá `1:1`).
3. **Polygon / Star (`Polygon`)**: Số cạnh `3..=64`, tùy chọn chế độ **Star** với `inner_radius_ratio` (`0.1..=0.95`) và bo góc đỉnh.
4. **Line / Arrow (`Line`)**: Đoạn thẳng với `stroke_width`, tùy chọn đầu mũi tên ở điểm đầu/cuối (`arrow_start`, `arrow_end`).
- **Tương tác chuột khi kéo vẽ Shape**:
  - Kéo tự do: tạo khung `[x0, y0, x1, y1]`.
  - Giữ `Shift`: khoá tỷ lệ `1:1` (hoặc snap góc `45°` đối với `Line`).
  - Giữ `Alt`: vẽ đối xứng từ tâm.
  - Giữ `Space` trong lúc kéo: dời toàn bộ hình đang vẽ (tương tự cơ chế `space_last_px` đã có ở `SelectRect`).
  - Snap theo Grid / Guides / Canvas / Layers (khi bật `snap_enabled`).

### 2.2 Nhóm Đường cong & Path Tools (`P` & `A`)
1. **Pen Tool (`P` — `grp-pen`)**:
   - **Click**: Đặt điểm neo góc nhọn (*Corner Anchor*, nối đoạn thẳng `LineTo`).
   - **Click + Drag**: Đặt điểm neo mượt (*Smooth Anchor*) kèm 2 tay đòn tiếp tuyến đối xứng (`handle_in`, `handle_out`) tạo đường cong Cubic Bézier (`CubicTo`).
   - **`Alt + Drag` khi đang đặt điểm** (hoặc kéo handle): Bẻ gãy 2 tay đòn độc lập tạo góc nhọn chuyển hướng (*Cusp Anchor*).
   - **Click lại điểm đầu**: Đóng kín đường cong (`ClosePath`); nhấn `Enter` để kết thúc đường mở (*Open Path*); `Backspace` lùi/xoá neo cuối.
   - **Rubber-band preview**: Hiển thị đoạn cong dự kiến từ điểm cuối tới vị trí con trỏ theo thời gian thực.
2. **Curvature Pen Tool (`Shift+P` trong `grp-pen`)**:
   - Người dùng chỉ cần click chuỗi điểm qua; hệ thống tự nội suy đường cong trơn đi qua các điểm (Catmull-Rom / Hobby spline chuyển sang Cubic Bézier), double-click một điểm để chuyển sang góc nhọn.
3. **Freeform Curve / Pencil (`grp-pen`)**:
   - Vẽ tay tự do chuỗi điểm như Lasso/Brush, sau đó làm mượt & khớp đường cong (*Ramer-Douglas-Peucker simplification + Schneider Cubic Bézier fitting*) thành vector path ít điểm neo.
4. **Path / Direct Selection Tool (`A` — `grp-path-select`)**:
   - **Path Selection**: Chọn, kéo di chuyển cả đối tượng shape/path trên `Vector Layer`.
   - **Direct Selection**: Chọn 1 hoặc nhiều điểm neo (`Shift+Click` / kéo khung chọn), kéo đổi vị trí neo, kéo tay đòn Bézier, đổi loại neo (`Corner` / `Smooth` / `Symmetric`), **Add Anchor** (click lên đoạn cong), **Delete Anchor** (click lên neo có sẵn), **Join / Split Path**.

### 2.3 Ba Chế độ Đầu ra (Tool Options Bar chuẩn Photoshop)
Trên thanh `Shape Options` / `Pen Options` (`right_panels.rs`), cho phép chọn **Output Mode** bằng `segmented_control`:
1. **`Shape` (mặc định)**: Tạo một `Vector Layer` mới (hoặc thêm `VectorItem` vào `Vector Layer` đang active) với **Fill** + **Stroke** chỉnh sửa được không phá huỷ.
2. **`Path`**: Lưu vào danh sách **Work Paths** của document (không tạo pixel/layer ngay), hỗ trợ các nút hành động nhanh: `Make Selection` (chuyển thành `SelectionMask` có feather/anti-alias), `Stroke Path` (vẽ dọc đường cong bằng `BrushEngine` đang cấu hình!), `Fill Path`, `Convert to Vector Mask`.
3. **`Pixels`**: Rasterize trực tiếp shape/path lên `Paint/Raster Layer` đang chọn (1 bước Undo `TilePixelDelta`), hữu ích khi muốn vẽ nhanh lên bitmap layer có sẵn.

---

## 3. Thuộc tính Tô & Viền (Fill & Stroke Styling)

- **Fill**: `None` | `Solid Color` (tái dùng `quick_color` / `color_picker_dialog`) | `Linear Gradient` / `Radial Gradient` (cộng hưởng khi làm `Gradient` tool!).
- **Stroke**:
  - `Color`, `Width (px)` (`0.5..=256 px`), `Opacity`.
  - `Align`: `Center` / `Inside` / `Outside` (đối với closed paths).
  - `LineCap`: `Butt` / `Round` / `Square` · `LineJoin`: `Miter` / `Round` / `Bevel`.
  - `Dash Pattern`: Solid / Dashed / Dotted / Custom `[dash, gap]`.
- **Boolean Operations (cho Shape trên cùng Vector Layer)**: `Combine (Union)`, `Subtract`, `Intersect`, `Exclude`.

---

## 4. Kiến trúc Thực thi tại Photon (`0%` GUI trong Core & `0` Divergences)

1. **Pure-Rust Deterministic Rasterizer trong `editor-core`**:
   - Không dùng `egui::Painter` hay GPU shader để xuất pixel cuối cùng (vì `editor-headless` không có GPU/GUI).
   - Triển khai module `vector.rs` trong `editor-core` (làm phẳng Cubic Bézier theo dung sai sub-pixel `0.15 px` bằng thuật toán chia đôi De Casteljau thích ứng, mở rộng nét stroke có Cap/Join/Dash, và rasterize bằng **analytic anti-aliased edge coverage** theo từng tile `256×256` giao với bounding box của path).
   - Bảo toàn **Straight RGBA8** sạch ở biên anti-alias và bỏ qua tile toàn `alpha == 0`.
2. **Live Preview Siêu nhẹ ở GUI (`canvas_stage.rs`)**:
   - Trong lúc kéo shape hoặc dựng điểm Pen, GUI vẽ đường viền/handles/anchor bằng `egui::Painter` (tốn `< 0.1 ms`), chưa chạm `editor-core`.
   - Khi hoàn tất shape / nhấn `Enter` / chỉnh sửa xong node trên `Vector Layer`, GUI gửi **1 `EditorCommand`** (`AddVectorItem`, `UpdateVectorItem`, `RasterizeShape`, `ConvertPathToSelection`, `StrokePathWithBrush`) xuống `editor-core`.
3. **Liên thông với Brush & Selection sẵn có**:
   - `StrokePathWithBrush`: Tái sử dụng trực tiếp [`brush.rs`](../../crates/apps/image-editor/core/src/brush.rs) — lấy mẫu điểm đều dọc đường cong Cubic Bézier theo chiều dài cung (`arc-length parameterization`), rồi gọi `apply_brush_stroke_atomic`!
   - `ConvertPathToSelection`: Nối thẳng vào đường `SelectPolygon` / `SelectionMask` anti-aliased đã có trong [`selection.rs`](../../crates/apps/image-editor/core/src/selection.rs).

---

## 5. Lộ trình Triển khai Đề xuất

| Pha | Nội dung | Tiêu chí hoàn thành |
|---|---|---|
| **Pha 1 — Shape Tools (`Rect`, `Ellipse`, `Polygon`, `Line`) & Rasterizer** | Mở khoá `EditorTool::Shape` (`U`), hỗ trợ mode `Pixels` và `Shape` (trên `Vector Layer`), Fill/Stroke cơ bản, `Shift`/`Alt`/`Space` + Snap, `vector.rs` deterministic trên tile `256×256`. | `Shape` hoạt động ở GUI & CLI (`add-shape`), replay `0` divergences. |
| **Pha 2 — Pen Tool (`P`) & Cubic Bézier Paths** | Thêm `EditorTool::Pen` (`P`) + `Path` mode, đặt/kéo anchor + tangent handles, `Alt+Drag` bẻ góc, `Curvature` mode, `Make Selection` & `Stroke Path` (dùng `brush.rs`). | Vẽ được đường cong trơn/góc, chuyển sang selection & stroke brush khớp giữa GUI và headless. |
| **Pha 3 — Direct Selection (`A`) & Freeform / Gradient Fill** | Chỉnh sửa anchor/handles hậu kỳ trên `Vector Layer`, thêm/xoá/chuyển loại node, `Freeform Pencil` curve fitting, hỗ trợ Gradient Fill & Boolean Ops. | Chỉnh sửa lại được vector layer sau khi đóng mở file `.ora`. |

---

## 6. Tiêu chí Kiểm chứng (Khi triển khai)

- `just check` **PASS 4/4** (`check_deps.py` sạch, `editor-core`/`editor-cli` `0%` GUI).
- Golden pixel tests cho `vector.rs`: hình tròn/vuông bo góc/đường cong Bézier ở các góc phóng đại mượt, không lỗi winding rule (`NonZero` / `EvenOdd`), không rò alpha ngoài bounding box.
- `StrokePathWithBrush` cho kết quả khớp 100% giữa GUI và `editor-headless` replay (`0` divergences).
- `0` idle GPU uploads và `0` pan/zoom recomposites trên `verify_phase9_editor.py`.
