# Kế hoạch Menu `Filter`, Tinh chỉnh Ánh sáng / Màu sắc / Curve / Auto / Gaussian Blur / Noise cho Photon Editor

- **Trạng thái**: ✅ Đã triển khai hoàn tất (2026-12-04, `0.1.9-dev` — đủ 12 Adjustments, 10 Spatial Filters, Auto Tone/Contrast/Color, `ALL_FILTER_CATALOG` + Live Preview Rule #15–#16).
- **Ngày lập**: 2026-12-03
- **Phạm vi**: `crates/apps/image-editor/{protocol,core,cli,gui}` (`L3`) & `crates/components/{comp-image,comp-egui-kit}` (`L2`)
- **Liên kết thiết kế**: Bổ trợ song song với [`editor-layer-types-plan.md`](editor-layer-types-plan.md) (`Adjustment Layer`) và tuân thủ Luật UI #15–#16 (`AGENTS.md` §4)
- **Mục tiêu cốt lõi**: Xây dựng hệ thống **Menu `Filter`**, **Menu `Image > Adjustments ▸`**, và nhóm lệnh **Auto (`Auto Tone` / `Auto Contrast` / `Auto Color`)** chuẩn Photoshop cho Photon Editor — vừa áp dụng trực tiếp lên **Layer / Mask / Selection** qua các modal **canvas không làm mờ + `Live Preview` bên trái + `Apply | Cancel` bên phải + tự động bung đủ chiều cao không scroll**, vừa dùng chung lõi xử lý thuần Rust với Adjustment Layer và đảm bảo **`0` divergences** khi replay trên `editor-headless`.

---

## 1. Hiện trạng Mã nguồn (Đã kiểm chứng)

| Thành phần | Trạng thái hiện tại | Vị trí mã nguồn |
|---|---|---|
| Top Bar Menu | Hiện có 8 menu: `File`, `Edit`, `Image`, `Layer`, `Select`, `View`, `Window`, `Help` (chưa có `Filter` và `Image > Adjustments`) | [`top_bar.rs`](../../crates/apps/image-editor/gui/src/components/top_bar.rs#L22-L31) |
| Color LUT ở L2 | `ColorAdjustParams` + `ColorAdjustLut` (`exposure`, `brightness`, `contrast`, `highlights`, `shadows`, `saturation`, `warmth`, `tint`) đã có sẵn ở `comp-image` | [`comp-image/src/color_adjust.rs`](../../crates/components/comp-image/src/color_adjust.rs#L1-L157) |
| Modal Shell Chuẩn Editor | `modal_dialog_with_footer_opts` hỗ trợ `transparent_backdrop: true` (`alpha = 0`) + `auto_fit_height: true` (`Image Size` / `Canvas Size` đã dùng `[Live Preview] --- [Apply \| Cancel]`) | [`comp-egui-kit/src/dialogs/custom.rs`](../../crates/components/comp-egui-kit/src/dialogs/custom.rs#L675-L892), [`editor-gui/src/main.rs`](../../crates/apps/image-editor/gui/src/main.rs#L1952-L1985) |
| Compositor & Mipmap | `TileMipCache`, `CompositorWorker` với `CancelToken`, `TiledSurface`/`TiledMask` sparse `256×256` | [`editor-core/src/pyramid.rs`](../../crates/apps/image-editor/core/src/pyramid.rs), [`compositor.rs`](../../crates/apps/image-editor/core/src/compositor.rs) |

---

## 2. Quy tắc UI/UX Bắt buộc cho Mọi Dialog Tinh chỉnh & Filter

Theo Luật UI #15–#16 ([`AGENTS.md`](../../AGENTS.md) §4 & [`crates/apps/image-editor/AGENTS.md`](../../crates/apps/image-editor/AGENTS.md)):

1. **Modal với Canvas không bị làm mờ (`transparent_backdrop: true`)**:
   - Dùng `modal_dialog_with_footer_opts` với `ModalDialogOptions { transparent_backdrop: true, auto_fit_height: true, fixed_height: None, .. }`.
   - Nền canvas giữ 100% màu sắc & độ sáng thật để đánh giá chỉnh sửa chính xác, trong khi vùng ngoài dialog vẫn bị chặn pointer click nhầm.
2. **Tự động bung đủ chiều cao khi vừa mở (`auto_fit_height: true`)**:
   - Mọi dialog phải tự bung hết chiều cao cần thiết theo nội dung ngay frame mở đầu tiên (và khi đổi mode/tab) để **không hiện thanh cuộn dọc** chừng nào viewport còn đủ không gian.
3. **Footer chuẩn: `Live Preview` bên trái — `Apply | Cancel` bên phải**:
   - Dùng `DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn])`:
     - Trái: nút toggle **`Live Preview`** (`Icon::Eye` / `Icon::EyeOff`, `.with_selected(live_preview)`, mặc định `true`).
     - Phải: **`Apply`** (`Enter`, `.with_enabled(can_confirm)`) và **`Cancel`** (`Esc`).
4. **Tương tác chuẩn với Selection & Layer**:
   - **Có `SelectionMask`**: Cả **Live Preview** lẫn **`Apply`** chỉ tác động lên các pixel nằm trong vùng chọn, hòa trộn mượt tại biên theo giá trị alpha (`0..=255`) của `SelectionMask` (giữ nguyên 100% pixel ngoài vùng chọn).
   - **`LayerEditTarget::Pixels` vs `Mask`**: Nếu đang focus vào `Mask`, các bộ điều chỉnh ánh sáng/tương phản/Curve/Levels/Blur/Noise/Invert tác động trực tiếp lên kênh xám `TiledMask` (`0..=255`)! Các phép chỉnh màu sắc thuần (Hue/Saturation, Color Balance) chỉ khả dụng khi focus `Pixels`.
   - **Bảo vệ an toàn**: Khóa thao tác nếu layer bị `locked == true` hoặc rỗng; tôn trọng `alpha_lock` (khi `alpha_lock == true`, giữ nguyên kênh alpha với các filter hình học/blur).
   - **Atomic Undo**: Chỉ ghi **1 bước Undo** (`HistoryOp::TilePixelDelta` hoặc `TileMaskDelta`) khi nhấn `Apply`; tắt `Live Preview` hoặc nhấn `Cancel`/`Esc` trả về trạng thái gốc với `0` byte biến đổi trên document.

---

## 3. Danh mục Menu & Tính năng Chi tiết

### 3.1 Nhóm Auto (`Image > Auto Tone / Auto Contrast / Auto Color`) — Không cần Dialog (1-Click)
Thực thi tức thì trên `active_layer` (hoặc vùng `SelectionMask` nếu có), 1 bước Undo:
1. **`Auto Tone` (`Shift+Ctrl+L`)**:
   - Tính histogram 256 mức riêng cho từng kênh `R`, `G`, `B` trên vùng pixel có `alpha > 0` (trong `SelectionMask`), cắt clip percentile `0.1%` đầu và `99.9%` cuối rồi giãn tuyến tính mỗi kênh về `[0..255]`.
2. **`Auto Contrast` (`Alt+Shift+Ctrl+L`)**:
   - Tính chung một cặp ngưỡng `min`/`max` từ histogram luminance (hoặc min/max của cả 3 kênh) để kéo giãn tương phản nhưng **giữ nguyên cân bằng màu** (không đổi tông màu).
3. **`Auto Color` (`Shift+Ctrl+B`)**:
   - Cân bằng vùng tối nhất về đen, vùng sáng nhất về trắng và trung hoà midtone (Grey-World / trung bình midtone về trung tính `R=G=B`) để khử ám màu.

### 3.2 Nhóm Chỉnh sửa Ánh sáng & Màu sắc (`Image > Adjustments ▸`)
*(Mỗi mục có Dialog chuẩn Live Preview riêng, và dùng chung thuật toán với `Adjustment Layer` trong [`editor-layer-types-plan.md`](editor-layer-types-plan.md)!)*

1. **Ánh sáng & Tương phản (Tone & Light)**:
   - **`Brightness / Contrast…`**: `Brightness` (`-100..+100`), `Contrast` (`-100..+100`), toggle `Use Legacy` (tuyến tính vs tone curve S-curve hiện đại).
   - **`Exposure…`**: `Exposure` (`-5.0..+5.0` EV), `Offset` (`-0.5..+0.5`), `Gamma Correction` (`0.10..9.99`).
   - **`Color & Light…`**: Phiên bản hợp nhất dùng trực tiếp `comp_image::ColorAdjustParams` (Exposure, Brightness, Contrast, Highlights, Shadows, Saturation, Warmth, Tint).
   - **`Shadows / Highlights…`**: Khôi phục chi tiết vùng tối (`Shadows %`, `Tone Width`, `Radius`) và vùng cháy sáng (`Highlights %`, `Tone Width`, `Radius`) dựa trên luminance map làm mờ cục bộ.
   - **`Levels…` (`Ctrl+L` — chú ý tách với Lasso nếu `Ctrl+L` chưa dùng; kiểm tra phím tắt!)**:
     - Hiển thị Histogram RGB / kênh đang chọn theo thời gian thực.
     - Kênh `Channel`: `RGB` / `Red` / `Green` / `Blue`.
     - 3 mốc đầu vào: `Input Black (0..253)`, `Gamma (0.10..9.99)`, `Input White (2..255)` + 2 mốc đầu ra `Output Black..White` + nút **`Auto`**.
   - **`Curves…` (`Ctrl+M`)**:
     - Khung đồ thị `256×256` có Histogram làm nền + lưới `4×4`.
     - Kênh `RGB` / `Red` / `Green` / `Blue`.
     - Click thêm điểm neo (tối đa 16 điểm), kéo chỉnh tự do, xoá điểm bằng kéo ra ngoài hoặc `Delete`; nội suy **Monotonic Cubic Hermite Spline (Fritsch-Carlson)** để không bao giờ bị vọt lố (*overshoot*) sinh LUT 256-entry.
     - Dropdown `Preset`: `Default (Linear)`, `Medium Contrast`, `Strong Contrast`, `Lighter`, `Darker`, `Linear Contrast`, `Negative` + nút **`Auto`**.

2. **Màu sắc (Color)**:
   - **`Hue / Saturation…` (`Ctrl+U`)**:
     - Chọn phạm vi `Master` hoặc 6 dải màu (`Reds`, `Yellows`, `Greens`, `Cyans`, `Blues`, `Magentas`).
     - Thanh trượt `Hue (-180..+180°)`, `Saturation (-100..+100)`, `Lightness (-100..+100)`, kèm checkbox `Colorize` (nhuộm đơn sắc).
   - **`Color Balance…` (`Ctrl+B`)**:
     - `Tone Balance` (`segmented_control`: `[Shadows | Midtones | Highlights]`).
     - 3 thanh trượt đối xứng: `Cyan ↔ Red`, `Magenta ↔ Green`, `Yellow ↔ Blue` (`-100..+100`), + toggle `Preserve Luminosity`.
   - **`Vibrance…`**: `Vibrance` (tăng bão hoà ưu tiên màu nhạt, bảo vệ tông da) + `Saturation`.
   - **`Black & White…` (`Alt+Shift+Ctrl+B`)**: Trộn 6 kênh màu (`Reds`, `Yellows`, `Greens`, `Cyans`, `Blues`, `Magentas`) về đơn sắc + tùy chọn `Tint` (Color + Hue/Sat).
   - **Tác vụ nhanh 1-click (không dialog)**: `Invert` (`Ctrl+I` khi focus Pixels), `Desaturate` (`Ctrl+Shift+U`), và có dialog cho `Threshold…` (`Level 1..255`), `Posterize…` (`Levels 2..255`), `Gradient Map…`.

### 3.3 Menu `Filter` (Thanh Menu Top Bar mới)
Bổ sung **`Filter`** vào `MENU_SPECS` của [`top_bar.rs`](../../crates/apps/image-editor/gui/src/components/top_bar.rs#L22-L31) (giữa `Select` và `View`), gồm:

- **`Last Filter` (`Ctrl+F`)**: Chạy lại bộ lọc vừa dùng gần nhất với cùng bộ tham số.
- **`Filter > Blur ▸`**:
  - **`Gaussian Blur…`**: `Radius (0.1..=250.0 px)`.
    - Thuật toán: Tách 2 pass 1D (**Separable Horizontal + Vertical**) với kernel chuẩn hoá $\sigma = \text{radius}$. Khi tính cho từng tile `256×256` trên `TiledSurface`, mở rộng vùng đọc thêm `pad = ceil(3 * radius)` sang các tile lân cận (**zero seam giữa các tile**!). Với `alpha` trong suốt, làm mờ theo kênh **premultiplied RGBA** rồi chia lại alpha để **không kéo viền đen từ pixel `alpha == 0`**.
    - Tối ưu bán kính lớn: khi `radius > 16 px` trong lúc kéo slider `Live Preview`, hoặc khi `active_lod > 0`, tự động downscale/sử dụng `TileMipCache` để preview mượt `< 16 ms` rồi tính LOD 0 chính xác khi `Apply`.
  - **`Box Blur…`**: `Radius (1..=250 px)` (sliding-window sum $O(1)$ per pixel, rất nhanh).
  - **`Motion Blur…`**: `Angle (-180..+180°)`, `Distance (1..=500 px)` (tích hợp dọc vector hướng).
  - **`Radial Blur…`**: `Method` (`[Spin | Zoom]`), `Amount (1..100)`, kéo tâm mờ trực tiếp trên canvas preview.
- **`Filter > Noise ▸`**:
  - **`Add Noise…`**: `Amount (0.1..=400 %)`, `Distribution` (`[Uniform | Gaussian]`), `Monochromatic` (toggle), và `Seed` (`u64`, tự sinh khi mở dialog và lưu nguyên vào `EditorCommand` — tính nhiễu bằng hàm băm tọa độ thuần `hash(seed, x, y, channel)` để **preview theo tile và `editor-headless` replay khớp 100% từng bit**!).
  - **`Median…`** *(Noise Reduction / Despeckle)*: `Radius (1..=32 px)` dùng **Huang's 2D Sliding-Window Histogram Median** (khử nhiễu muối tiêu mà vẫn giữ sắc nét cạnh).
  - **`Reduce Noise…`**: Làm mịn giữ cạnh (**Bilateral Filter** / `Strength`, `Preserve Details`, `Reduce Color Noise`).
- **`Filter > Sharpen ▸`**:
  - **`Unsharp Mask…`**: `Amount (1..=500 %)`, `Radius (0.1..=100 px)`, `Threshold (0..=255)` — tái dùng trực tiếp lõi `Gaussian Blur` (`sharpened = orig + amount * (orig - blurred)` khi `|orig - blurred| >= threshold`).
  - **`Sharpen`** / **`Sharpen More`** (1-click 3×3 convolution kernel).
- **`Filter > Other / Stylize ▸`**:
  - **`High Pass…`**: `Radius (0.1..=250 px)` (`out = 128 + (orig - gaussian_blur(orig))` — kết hợp với Blend Mode `Overlay`/`Soft Light` để làm nét ảnh chân dung/phong cảnh).
  - **`Mosaic / Pixelate…`**: `Cell Size (2..=200 px)` (tính trung bình premultiplied-alpha theo ô vuông `cell × cell` căn theo tọa độ canvas).
  - **`Vignette…`**: `Amount (-100..+100)`, `Midpoint (0..100)`, `Roundness (-100..+100)`, `Feather (0..100)`.

---

## 4. Kiến trúc Thực thi & Live Preview (`editor-core` + `editor-gui`)

1. **Command & Replay (`editor-protocol` & `editor-core`)**:
   - Thêm các command tất định, `0` pixel payload:
     - `ApplyColorAdjustment { spec: AdjustmentSpec }` (chỉ chạm `TilePixelDelta` trong `layer_bounds ∩ selection_bounds`).
     - `ApplyAutoAdjustment { kind: AutoAdjustmentKind }` (`AutoTone`, `AutoContrast`, `AutoColor`).
     - `ApplyFilter { spec: FilterSpec }` (`GaussianBlur`, `BoxBlur`, `MotionBlur`, `RadialBlur`, `AddNoise { seed, .. }`, `Median`, `ReduceNoise`, `UnsharpMask`, `HighPass`, `Mosaic`, `Vignette`).
   - Tách riêng module `crates/apps/image-editor/core/src/filters.rs` (chứa LUT builders, histogram, monotonic spline, separable premultiplied Gaussian, Huang median, coordinate-hashed deterministic noise) — `0%` GUI deps, song song hoá theo tile `256×256` bằng `rayon`.
2. **Kiến trúc Live Preview Không giật trên `canvas_stage.rs`**:
   - Khi mở bất kỳ Adjustment/Filter modal nào với `Live Preview = ON`:
     - Không biến đổi `EditorDocument` gốc.
     - Đưa `ActiveFilterPreview` (dạng `AdjustmentSpec` hoặc `FilterSpec` + `active_layer_id` + `edit_target` + `selection_revision`) vào `CompositorWorker` (hoặc cache preview theo `(doc_revision, filter_hash, tile_coord, lod)`).
     - `CompositorWorker` chỉ tính trước cho **các tile đang nhìn thấy trên viewport** ở `active_lod`, có `CancelToken` (`latest_epoch`) huỷ ngay job cũ khi người dùng kéo thanh trượt hoặc kéo điểm Curve!
     - Nếu người dùng tắt `Live Preview`, `CompositorWorker` vẽ lại từ cache gốc ngay lập tức (`0` recomposite tốn kém nhờ `CpuCompositeCache`).
3. **CLI (`editor-cli`)**:
   - Bổ sung nhóm subcommand `adjust <kind> ...`, `auto <tone|contrast|color>`, `filter <gaussian-blur|add-noise|unsharp-mask|...>`, giúp test headless & MCP automation trực tiếp.

---

## 5. Lộ trình Triển khai Đề xuất

| Pha | Nội dung chính | Giá trị mang lại |
|---|---|---|
| **Pha 1 — Quy tắc Modal + Auto + Tone/Color LUT (`Brightness/Contrast`, `Exposure`, `Color&Light`, `Hue/Sat`, `ColorBalance`, `Levels`, `Curves`, `Invert/Threshold/Posterize`)** | Dựng `filters.rs` (histogram + monotonic spline + LUT + Selection feather blend), `ActiveFilterPreview` trong `CompositorWorker`, đủ modal `transparent_backdrop: true` + `auto_fit_height: true` + `[Live Preview] --- [Apply \| Cancel]`, Menu `Image > Adjustments ▸` & `Auto`. | Phủ 80% nhu cầu chỉnh sáng/màu/curve hằng ngày; dùng lại được ngay cho `Adjustment Layer`. |
| **Pha 2 — Menu `Filter`: Blur (`Gaussian`, `Box`, `Motion`, `Radial`) & Sharpen (`Unsharp Mask`, `High Pass`)** | Separable premultiplied-alpha Gaussian trên tile + guard halo `ceil(3*sigma)` (`0` seam), tối ưu LOD preview khi bán kính lớn, `Ctrl+F` Last Filter. | Mở khoá bộ công cụ làm mờ, làm nét, tách tần số chuẩn studio. |
| **Pha 3 — Noise (`Add Noise`, `Median`, `Reduce Noise`) & Stylize (`Mosaic`, `Vignette`, `Shadows/Highlights`)** | Hash noise tất định theo `(seed, x, y, ch)`, Huang sliding median, bilateral edge-preserving denoise, hoàn thiện bộ `Filter`. | Khép kín toàn bộ menu `Filter` chuẩn Photoshop với replay `0` divergences. |

---

## 6. Tiêu chí Kiểm chứng (Khi triển khai)

- `just check` **PASS 4/4** (`check_deps.py`, `fmt`, `clippy -D warnings`, `cargo test --workspace`).
- **Kiểm chứng Luật Dialog (#15–#16)**:
  - Unit/UI test xác nhận các dialog tinh chỉnh mở với `transparent_backdrop: true` (`0` dimmed scrim), nút `Live Preview` nằm bên trái `Apply | Cancel`, và `auto_fit_height` không xuất hiện scrollbar khi màn hình còn chỗ.
- **Kiểm chứng Pixel & Tile**:
  - `GaussianBlur` trên layer cắt qua ranh giới nhiều tile `256×256` không có vệt đường nối (seam) và không có quầng đen quanh biên trong suốt.
  - `AddNoise` giữa Live Preview / GUI `Apply` / `editor-headless` replay khớp **100% từng byte** (`0` divergences).
  - Selection mask với feather `> 0`: pixel ngoài selection giữ nguyên `0` thay đổi; pixel tại biên feather được blend đúng trọng số; layer bị lock bị từ chối an toàn.
  - `verify_phase9_editor.py`: `0` idle GPU uploads khi hộp thoại đứng yên.
