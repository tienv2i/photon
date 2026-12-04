# Kế hoạch Phân tầng & Kiểu Layer cho Photon Editor (`Paint` / `Vector` / `Adjustment` / `Group`)

- **Trạng thái**: ✅ Đã triển khai hoàn tất (`0.1.9-dev` — Paint, Vector, Text, Adjustment Layer, `LayerKind::Group` với cây lồng nhau + kế thừa visibility + `Ctrl+G`, và `LayerProperties` gồm `fill_opacity`, `color_tag`, `blend_if`).
- **Ngày lập**: 2026-12-03
- **Phạm vi**: `crates/apps/image-editor/{protocol,core,cli,gui}` (`L3`) & `crates/components/comp-image` (`L2`)
- **Mục tiêu cốt lõi**: Hiện thực hoá hệ thống **phân tầng layer đa loại** (`Paint/Raster`, `Vector`, `Adjustment`, `Group`) thay thế các placeholder hiện có trong `LayerContent`, tận dụng hạ tầng `256×256` sparse CoW, `TileMipCache`, `3-Tier Projection Cache`, bảo toàn `.ora` round-trip và `0` divergences trên `editor-headless`.

---

## 1. Hiện trạng Mã nguồn (Đã kiểm chứng)

| Thành phần | Trạng thái hiện tại | Vị trí mã nguồn |
|---|---|---|
| Enum `LayerKind` | Đã khai báo đủ `Raster`, `Vector`, `Text`, `Group`, `Adjustment` | [`editor-protocol/src/lib.rs`](../../crates/apps/image-editor/protocol/src/lib.rs#L117-L124) |
| Enum `LayerContent` | Mới chỉ `Raster(TiledSurface)` hoạt động; 4 loại còn lại là `*Placeholder` | [`editor-core/src/document.rs`](../../crates/apps/image-editor/core/src/document.rs#L42-L61) |
| Compositor & 3-Tier Cache | Chỉ composite `LayerContent::Raster`; `hash_layer_range` bỏ qua các placeholder | [`editor-core/src/compositor.rs`](../../crates/apps/image-editor/core/src/compositor.rs#L133-L140), [`blend.rs`](../../crates/apps/image-editor/core/src/blend.rs) |
| Color LUT ở L2 | `ColorAdjustParams` + `ColorAdjustLut` (`256-entry` LUT + fixed-point saturation) đã có sẵn | [`comp-image/src/color_adjust.rs`](../../crates/components/comp-image/src/color_adjust.rs#L1-L157) |
| Persistence `.ora` | Lưu/đọc layer raster + mask + `clipped` + saved selections; chưa có stack lồng group / metadata vector & adjustment | [`editor-core/src/io.rs`](../../crates/apps/image-editor/core/src/io.rs) |

---

## 2. Kiến trúc Phân tầng Layer

### 2.1 Paint Layer (`LayerKind::Raster`) — Nền tảng & Hoàn thiện
- **Bản chất**: Layer pixel trực tiếp trên `TiledSurface` (`256×256` sparse CoW).
- **Đã có**: Brush, Eraser, Selection Fill/Clear, Layer Mask (`Pixels`/`Mask` focus, `Link/Unlink`, `Apply`, `Invert`, `Solo`/`Rubylith`), Clipping Mask, 7 Blend Modes.
- **Bổ sung cần thiết khi có đa loại layer**:
  - Phân biệt rõ trong UI/Layers Panel bằng badge loại layer (`Paint`, `Vector`, `Adjustment`, `Group`).
  - Lệnh **Rasterize Layer** (`Convert to Paint Layer`): chuyển đổi `Vector` hoặc `Text` (hoặc merge `Adjustment` xuống) thành `TiledSurface` trong 1 bước Undo `HistoryOp`.
  - Khi người dùng chọn tool raster (`Brush`, `Eraser`, `Fill`) trên `Vector` / `Group` (mà không đang focus `Mask`): chặn an toàn kèm thông báo rõ ràng hoặc gợi ý Rasterize (trừ `Mask` luôn vẽ được bằng Brush/Eraser!).

### 2.2 Vector Layer (`LayerKind::Vector`) — Tham số hoá & Sắc nét vô hạn
- **Cấu trúc dữ liệu thuần (`editor-protocol` & `editor-core`)**:
  - `VectorLayerData { items: Vec<VectorItem>, revision: u64 }`
  - Mỗi `VectorItem` gồm:
    - `geometry`: `Rect` (có bo góc), `Ellipse`, `Polygon/Star`, `Line`, hoặc `Path(Vec<PathCommand>)` (`MoveTo`, `LineTo`, `CubicTo`, `Close`).
    - `fill`: `Option<PaintStyle>` (`Solid([u8; 4])` / `LinearGradient` / `RadialGradient`).
    - `stroke`: `Option<StrokeStyle>` (paint, `width_px`, `cap`, `join`, `dash_array`, `align`: Inside/Center/Outside).
    - `transform`: ma trận 2D cục bộ (hỗ trợ Transform không mất nét trước khi rasterize!).
- **Chiến lược Render — Lazy Tile Cache (`0` phân mảnh Compositor)**:
  - Thay vì viết lại toàn bộ bộ trộn màu W3C + Clipping + Mask + Mipmap cho vector, mỗi `VectorLayerData` duy trì một **bản cache `TiledSurface` nội bộ** được rasterize lười theo vùng bounding box (chỉ render các tile `256×256` giao với hình vector) mỗi khi `vector_revision` đổi.
  - Nhờ đó `CompositorWorker`, `TileMipCache`, `3-Tier Projection Cache`, `TiledMask`, `Clipping Mask`, và `Selection` (load alpha từ layer) hoạt động **đồng nhất 100%** với Paint Layer.
  - Khi phóng to zoom sâu hoặc chạy `ResizeImage` / `Transform`, vector được rasterize lại từ hình học gốc $\rightarrow$ **không bị vỡ/răng cưa**.
- **Persistence `.ora`**:
  - Ghi fallback PNG bình thường vào `data/layer_*.png` (để Krita/GIMP vẫn mở được file `.ora` của Photon), đồng thời lưu định nghĩa vector chuẩn trong thuộc tính/node `<photon:vector>` của `stack.xml` (hoặc tệp `data/vector_<id>.json` trong zip `.ora`) để mở lại vẫn giữ nguyên khả năng chỉnh sửa node/shape.

### 2.3 Adjustment Layer (`LayerKind::Adjustment`) — Chỉnh màu Không phá huỷ
- **Cấu trúc dữ liệu (`AdjustmentSpec` — enum serde thuần)**:
  - **Nhóm cơ bản (LUT 1D/O(1) — Pha 1)**:
    - `ColorLight(ColorAdjustParams)` — tái dùng trực tiếp logic từ [`comp-image/src/color_adjust.rs`](../../crates/components/comp-image/src/color_adjust.rs) (Exposure, Brightness, Contrast, Highlights, Shadows, Saturation, Warmth, Tint).
    - `BrightnessContrast`, `HueSaturation` (HSL shift toàn phần hoặc theo kênh màu), `Invert`, `Threshold`, `Posterize`, `SolidColorFill` / `GradientMap`.
  - **Nhóm nâng cao (Pha 2)**:
    - `Levels` (input black/gamma/white + output min/max cho Master/R/G/B).
    - `Curves` (tập điểm neo Catmull-Rom/Monotonic Cubic Spline sinh LUT 256-entry cho Master/R/G/B).
    - `ColorBalance` (Shadows / Midtones / Highlights), `BlackAndWhite` (trọng số 6 kênh màu).
- **Nguyên lý Composite (`blend.rs` & `compositor.rs`)**:
  - Adjustment Layer **không cấp phát `TiledSurface`** (`0` pixel tile RAM!). Mặc định khi tạo mới được gắn `TiledMask` chế độ `RevealAll` (`default_value = 255`, vẫn `0` tile RAM cho tới khi tô mask!).
  - Trong vòng lặp composite từng tile `256×256`:
    1. Lấy ảnh tổng hợp hiện tại `dst` của các layer bên dưới.
    2. Tính màu sau điều chỉnh `adj = apply_adjustment(dst, spec)`.
    3. Trộn `adj` đè lên `dst` theo tỷ lệ `alpha_eff = opacity * mask_alpha * clip_alpha` (và áp dụng `BlendMode` của chính Adjustment Layer nếu khác `Normal`, ví dụ Adjustment `Curves` đặt mode `Luminosity` hoặc `Multiply`).
  - **Clipping Mask cho Adjustment Layer**: Nếu `clipped_to_below == true`, Adjustment Layer chỉ tác động lên kết quả của layer base bên dưới (tương tự Photoshop `Create Clipping Mask` `Ctrl+Alt+G`), không ảnh hưởng toàn bộ nền phía dưới base.
  - **Bất biến bắt buộc với `3-Tier Projection Cache` (`compositor.rs`)**:
    - Trong `hash_layer_range` ([`compositor.rs`](../../crates/apps/image-editor/core/src/compositor.rs#L133-L140)), phải hash cả `AdjustmentSpec` (và `Vector` revision) để tránh cache stale.
    - Trong `compute_projection_partition` ([`compositor.rs`](../../crates/apps/image-editor/core/src/compositor.rs#L180-L188)), **`above_all_normal` bắt buộc phải trả `None`** nếu trong `above_range` có bất kỳ `Adjustment` layer nào chưa bị clip xuống riêng một base nằm trong `above_range`, vì Adjustment Layer đọc trực tiếp kết quả pixel của `Below` + `Active`!

### 2.4 Layer Group (`LayerKind::Group`) — Tổ chức Cây & Pass-Through
- **Mô hình dữ liệu**:
  - Thêm `parent_id: Option<LayerId>` và `expanded: bool` vào `LayerMetadata` (hoặc cấu trúc cây tường minh), giữ thứ tự duyệt đệ quy deterministic.
  - Hai chế độ blend của Group:
    - **`PassThrough` (mặc định chuẩn Photoshop)**: Các Adjustment/Blend Mode bên trong Group vẫn tương tác với các layer bên dưới Group (trừ khi Group bị cô lập).
    - **`Normal` (Isolated Group)**: Composite tất cả con của Group vào 1 buffer tile tạm `256×256`, sau đó mới áp dụng `group.opacity`, `group.mask`, `group.blend_mode` một lần lên stack bên dưới.
- **`.ora` Persistence**: Ánh xạ trực tiếp sang thẻ `<stack>` lồng nhau chuẩn OpenRaster (`comp-image::ora`).

---

## 3. UI/UX Layers Panel, Properties & Menu Completeness

1. **Layers Panel (`right_panels.rs`)**:
   - Biểu tượng phân biệt loại layer ngay trên thumbnail/tên: Paint (pixel thumb), Vector (badge hình khối/path), Adjustment (icon bánh răng/biểu đồ điều chỉnh + mask thumb mặc định), Group (icon thư mục mũi tên đóng/mở + thụt lề các layer con).
   - Nút tạo nhanh ở thanh đáy Layers Panel: `Add Paint Layer`, `Add Group`, `Add Adjustment Layer ▸` (popup menu chọn loại adjustment).
   - Double-click hoặc chọn Adjustment Layer mở **Adjustment Properties** (trong tab `<Tool/Layer> Options` hoặc panel Properties tích hợp, cập nhật `gesture_id` để kéo slider realtime không tạo hàng chục bước Undo).
2. **Menu Completeness (`top_bar.rs`)**:
   - `Layer > New ▸`: `Paint Layer…`, `Group`, `Group from Selected Layers (Ctrl+G)`.
   - `Layer > New Adjustment Layer ▸`: `Brightness/Contrast…`, `Hue/Saturation…`, `Color & Light…`, `Levels…`, `Curves…`, `Invert`, `Threshold…`, `Black & White…`.
   - `Layer > Rasterize ▸`: `Vector / Shape Layer`, `All Vector Layers`.

---

## 4. Lộ trình Triển khai Đề xuất

| Pha | Nội dung chính | Crate chạm tới |
|---|---|---|
| **Pha 1 — Adjustment Layers + Paint Layer Polish** | `AdjustmentSpec` (LUT-based + `ColorAdjustParams`), composite pass trong `blend.rs`, sửa `compute_projection_partition` ở `compositor.rs`, Properties UI + `gesture_id`, `.ora` `<photon:adjustment>`, lệnh `RasterizeLayer`. | `editor-protocol`, `editor-core`, `editor-cli`, `editor-gui` |
| **Pha 2 — Vector Layer Core & Rendering** | `VectorLayerData` + pure-Rust tile rasterizer (kết nối với `editor-shape-curve-tools-plan.md`), lazy `TiledSurface` cache, `Rasterize`, `.ora` `<photon:vector>` + PNG fallback. | `editor-protocol`, `editor-core`, `editor-cli`, `editor-gui` |
| **Pha 3 — Layer Group (`PassThrough` / `Normal`)** | Cây layer `parent_id`/`expanded`, Group isolation composite trên tile `256×256`, kéo-thả vào/ra Group, Group Mask, nested `<stack>` `.ora` & `.psd` group import. | `editor-protocol`, `editor-core`, `comp-image`, `editor-cli`, `editor-gui` |

---

## 5. Tiêu chí Kiểm chứng (Khi triển khai)

- `just check` **PASS 4/4** (`check_deps.py` xác nhận `editor-core` và `editor-cli` vẫn `0%` GUI).
- **Pixel-exact & Zero-leak**:
  - Adjustment Layer rỗng (`RevealAll`, params mặc định) tốn **`0` tile pixel RAM** và không đổi kết quả composite.
  - Adjustment Layer có Mask & Clipping Mask tác động đúng vùng và `3-Tier Projection Cache` cập nhật đúng khi kéo slider bên dưới/bên trên Adjustment Layer.
  - Vector Layer sau `ResizeImage` 4× giữ nét vector gốc sắc nét; `Rasterize` chuyển đúng sang `LayerKind::Raster`.
  - `.ora` save/reload bảo toàn 100% Adjustment params, Vector items, Group tree và fallback PNG.
  - Replay `commands.jsonl` trên `editor-headless` đạt **`0` divergences** và GUI giữ **`0` idle GPU uploads**.
