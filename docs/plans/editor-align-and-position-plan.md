# Kế hoạch Bộ Công cụ Align, Distribute & Căn chỉnh Vị trí cho Photon Editor

- **Trạng thái**: ✅ Đã triển khai hoàn tất (2026-12-04, `0.1.9-dev` — 6 Align, Distribute, panel Align độc lập, Object-level Align, Snap biên/tâm Object & Smart Distance Guides `XX px`).
- **Ngày lập**: 2026-12-03
- **Phạm vi**: `crates/apps/image-editor/{protocol,core,cli,gui}` (`L3`)
- **Mục tiêu cốt lõi**: Bổ sung bộ công cụ **Align** (căn mép/tâm), **Distribute** (phân bố đều tâm/cạnh/khoảng cách), **Key Object**, **Numeric Position (`X/Y/W/H`)**, và **Smart Distance Guides** trên nền tảng `MoveLayer` / `selected_layer_ids` / `Snap` sẵn có của Photon Editor, đảm bảo Undo nguyên tử 1 bước (`HistoryOp::Batch`), Menu Completeness, và `0` divergences trên `editor-headless`.

---

## 1. Hiện trạng Mã nguồn (Đã kiểm chứng)

| Thành phần | Trạng thái hiện tại | Vị trí mã nguồn |
|---|---|---|
| Dịch chuyển Layer & Mask | Đã có `MoveLayer`, `MoveLayerMask` (có `gesture_id`), `FitLayerToCanvas` | [`editor-protocol/src/lib.rs`](../../crates/apps/image-editor/protocol/src/lib.rs#L731-L828) |
| Chọn nhiều layer & Bounds | `selected_layer_ids: Vec<LayerId>`, `bounds_px()` $O(1)$ chặt theo pixel không trong suốt (không bị phình 256px) | [`editor-core/src/tile.rs`](../../crates/apps/image-editor/core/src/tile.rs#L82-L85), [`document.rs`](../../crates/apps/image-editor/core/src/document.rs#L238) |
| Smart Snapping khi kéo Move Tool | Đã có `compute_layer_snap`, `snap_axis_anchors`, `ActiveSnapLine` snap tới **Canvas (mép + tâm)**, **Guides**, **Grid**, và **Layer khác (mép + tâm)**; giữ `Ctrl` tạm tắt snap | [`canvas_stage.rs`](../../crates/apps/image-editor/gui/src/components/canvas_stage.rs#L790-L980) |
| Nudge bằng bàn phím | Đã có `Arrow` (`1 px`) và `Shift+Arrow` (`10 px`) cho Move Tool & Selection | [`main.rs`](../../crates/apps/image-editor/gui/src/main.rs#L1795-L1895) |
| **Align / Distribute / Numeric `X,Y` / Distance Guides** | **Chưa có** command, UI trong `Move Options`, hay menu `Layer > Align / Distribute` | [`top_bar.rs`](../../crates/apps/image-editor/gui/src/components/top_bar.rs#L1221-L1322), [`right_panels.rs`](../../crates/apps/image-editor/gui/src/components/right_panels.rs) |

---

## 2. Thiết kế Chi tiết Bộ Công cụ Align & Căn chỉnh Vị trí

### 2.1 Nhóm Align (6 phép căn chuẩn Photoshop / Figma)
Áp dụng lên tập hợp mục tiêu theo **bounding box thực** (`bounds_px` trong không gian canvas):
1. **Horizontal**:
   - `AlignLeft`: mép trái (`x0`) khớp với `target_rect.x0`
   - `AlignCenterX`: tâm ngang (`(x0 + x1) / 2`) khớp với `target_rect.center_x`
   - `AlignRight`: mép phải (`x1`) khớp với `target_rect.x1`
2. **Vertical**:
   - `AlignTop`: mép trên (`y0`) khớp với `target_rect.y0`
   - `AlignCenterY`: tâm dọc (`(y0 + y1) / 2`) khớp với `target_rect.center_y`
   - `AlignBottom`: mép dưới (`y1`) khớp với `target_rect.y1`

### 2.2 Tham chiếu đích (`AlignReference`)
Quyết định `target_rect` mà các layer được chọn sẽ căn vào:
- **`Auto` (mặc định thông minh chuẩn Photoshop)**:
  - Nếu có `SelectionMask` đang active $\rightarrow$ căn theo `selection.bounds_px`.
  - Nếu chọn `>= 2` layer $\rightarrow$ căn theo hợp bounding box của các layer đang chọn (`Layers`).
  - Nếu chỉ chọn `1` layer (và không có selection) $\rightarrow$ căn theo `Canvas` (`[0, 0, canvas_w, canvas_h]`, cực kỳ tiện để căn giữa màn hình bằng 1 click!).
- **`Canvas`**: Luôn căn vào khung `[0, 0, canvas_w, canvas_h]`.
- **`Selection`**: Căn vào `selection.bounds_px` (disable khi không có selection).
- **`KeyObject(LayerId)`**: Khi người dùng chọn `>= 2` layer và click chọn một layer làm **Key Object** (viền neo đậm hơn), `target_rect` là `bounds_px` của Key Object và **Key Object đứng yên**, chỉ các layer khác dịch chuyển theo nó!

### 2.3 Nhóm Distribute (Phân bố đều vị trí & khoảng cách)
Yêu cầu tối thiểu **`>= 3` layer** hợp lệ (hoặc `>= 2` khi phân bố khoảng cách trong `Selection`/`Canvas`):
1. **Distribute theo Cạnh / Tâm (6 kiểu)**:
   - `DistributeLeft`, `DistributeCenterX`, `DistributeRight`
   - `DistributeTop`, `DistributeCenterY`, `DistributeBottom`
   - Sắp xếp các layer theo tọa độ trục tương ứng; giữ cố định phần tử đầu và cuối (hoặc trong vùng chọn), chia đều bước tọa độ cho các phần tử ở giữa.
2. **Distribute Spacing (Khoảng hở đều — chuẩn Photoshop & Figma)**:
   - `DistributeSpacingHorizontal` / `DistributeSpacingVertical`:
     - Chế độ `Auto`: lấy tổng khoảng trống giữa cạnh đầu và cạnh cuối trừ tổng kích thước các layer, chia đều cho `(n - 1)` khoảng hở.
     - Chế độ `FixedGap(gap_px)`: giữ nguyên layer đầu (hoặc Key Object) và xếp các layer tiếp theo cách nhau đúng `gap_px` pixel (ví dụ `8 px`, `16 px`).

### 2.4 Căn chỉnh Vị trí Số học & Smart Distance Guides
1. **Position Inspector trong `Move Options` (`right_panels.rs`)**:
   - Hiển thị **Reference Point 9 điểm** (`TL / TC / TR / ML / MC / MR / BL / BC / BR`) + 4 ô số:
     - `X`, `Y` (tọa độ canvas của Reference Point đang chọn trên layer / nhóm layer đang chọn; nhập số trực tiếp để dịch chuyển tới đúng tọa độ nguyên).
     - `W`, `H` (chỉ đọc ở `Move Options`, hoặc liên kết sang `Scale / Free Transform` khi `editor-transform-plan.md` được triển khai).
   - Nút nhanh `Center in Canvas` (căn giữa cả X lẫn Y trong 1 click) và `Snap to Pixel` (làm tròn `offset` về nguyên khi dùng vector/transform).
2. **Smart Distance Readouts (`Alt + Hover` trên Canvas với Move Tool)**:
   - Khi đang chọn 1 layer (hoặc nhóm layer) bằng Move Tool và giữ `Alt` di chuột lên layer khác hoặc vùng trống canvas: vẽ các đường đo khoảng cách bằng pixel (`top`, `bottom`, `left`, `right` tới mép canvas hoặc tới layer đang trỏ) bằng `egui::Painter` (`0` thay đổi document).
3. **Equal Spacing Smart Snap (Mở rộng `compute_layer_snap` trong `canvas_stage.rs`)**:
   - Khi kéo một layer dọc theo hàng/cột đã có 2 layer khác, tự động dò khoảng cách lặp (`gap1 == gap2` trong phạm vi `tol_px`) và hiển thị cặp đường đo khoảng cách đối xứng để người dùng căn đều trực tiếp bằng tay như Figma/Photoshop.

---

## 3. Thiết kế Protocol, Core & Undo/Redo

### 3.1 Protocol (`editor-protocol`)
Thêm vào `EditorCommand`:
- `AlignLayers { layer_ids: Vec<LayerId>, kind: AlignKind, reference: AlignReference }`
- `DistributeLayers { layer_ids: Vec<LayerId>, kind: DistributeKind, reference: AlignReference }`
- `DistributeLayerSpacing { layer_ids: Vec<LayerId>, axis: AlignAxis, gap_px: Option<i32>, key_layer_id: Option<LayerId> }`
- `SetLayerPosition { layer_id: LayerId, anchor_x: f32, anchor_y: f32, x: i32, y: i32 }`

### 3.2 Quy tắc Thực thi trong `editor-core`
1. **Lọc layer hợp lệ & Bảo toàn `mask_linked`**:
   - Chỉ tác động lên các layer nằm trong `layer_ids` mà `!layer.meta.locked` và có `canvas_bounds_px().is_some()` (nếu layer trống hoặc đang lock thì bỏ qua an toàn; trả lỗi có cấu trúc nếu không có layer nào hợp lệ).
   - Vì mỗi phép dịch chuyển tạo `HistoryOp::MoveLayer`, khi `mask_linked == true` thì `MoveLayer` trong `editor-core` đã tự động dịch chuyển `mask_offset` đi kèm! Nếu `mask_linked == false` và layer có mask, giữ nguyên vị trí mask (hoặc tách tùy chọn chỉ di chuyển pixels).
2. **Single Atomic Undo Step**:
   - Toàn bộ các `HistoryOp::MoveLayer` trong một lệnh Align / Distribute được gom vào **1 `HistoryOp::Batch(ops)`** duy nhất (Ví dụ: `"Align Horizontal Centers"`, `"Distribute Spacing (16 px)"`), nhấn `Ctrl+Z` 1 lần khôi phục đồng loạt tất cả các layer.
3. **Zero Pixel Copy & Determinism**:
   - Align/Distribute chỉ cập nhật `offset_x` / `offset_y` (`i32`) — **`0` byte pixel được cấp phát hay sao chép**, tốc độ `< 0.1 ms` ngay cả trên canvas `16K×16K` với 50 layer, và **khớp 100% khi replay** trên `editor-headless`.

---

## 4. Giao diện & Menu Completeness (`editor-gui` & `editor-cli`)

1. **`Move Options` (`right_panels.rs`)**:
   - Hàng nút icon **Align** (`6` icon nút: Left / CenterH / Right / Top / CenterV / Bottom).
   - Hàng nút icon **Distribute** (`6` icon nút + `Distribute Spacing H/V` + ô nhập `Gap` tùy chọn).
   - Dropdown `Align To`: `Auto` | `Canvas` | `Selection` | `Key Object`.
   - Khối `Position`: Reference Point 9 ô nhỏ + `X` / `Y` + `W` / `H`.
   - Trạng thái `enabled` phản ánh chính xác điều kiện thực thi (ví dụ `Align` enabled khi có `>= 1` layer unlocked + có bounds; `Distribute` enabled khi có `>= 3` layer hợp lệ, hoặc `>= 2` với Spacing có `FixedGap`/`Selection`/`Canvas`).
2. **Top Bar Menu (`top_bar.rs` — Menu Completeness)**:
   - `Layer > Align ▸`: đủ 6 kiểu + `Align Layers to Selection` / `Center in Canvas`.
   - `Layer > Distribute ▸`: đủ 6 kiểu + `Distribute Horizontally/Vertically` (Spacing).
3. **CLI (`editor-cli`)**:
   - `photon-image-editorctl align <left|center-x|right|top|center-y|bottom> [--to auto|canvas|selection|key:<ID>] [--layers <ID>...]`
   - `photon-image-editorctl distribute <top|center-y|bottom|left|center-x|right|spacing-h|spacing-v> [--gap <PX>] [--layers <ID>...]`

---

## 5. Lộ trình Triển khai Đề xuất

| Pha | Nội dung | Độ phức tạp |
|---|---|---|
| **Pha 1 — Core Align / Distribute + Move Options UI + Menu** | `AlignLayers`, `DistributeLayers`, `DistributeLayerSpacing`, `SetLayerPosition`, `HistoryOp::Batch`, UI 6+6 nút + `Align To` + `X/Y` trong `Move Options`, `Layer > Align/Distribute`, CLI. | Vừa (tái dùng 100% `MoveLayer` & `bounds_px`) |
| **Pha 2 — Key Object + Smart Distance & Equal Spacing Guides** | Chọn Key Object trên canvas/Layers panel (`Alt+Click` hoặc `Click` thêm trên tập đang chọn), `Alt + Hover` distance readout, Equal Spacing snap trong `compute_layer_snap`. | Vừa |

---

## 6. Tiêu chí Kiểm chứng (Khi triển khai)

- `just check` **PASS 4/4** (`check_deps.py`, `fmt`, `clippy -D warnings`, `cargo test --workspace`).
- Unit tests trong `editor-core`:
  - `Align` từng chế độ trên 1 layer (`Canvas`), trên `Selection`, trên nhiều layer có `offset` âm và `bounds_px` lệch góc, và với `KeyObject` (Key Object không đổi tọa độ).
  - `Distribute` & `DistributeSpacing` giữ cố định 2 đầu mút, các khoảng hở sai lệch tối đa `<= 1 px` do làm tròn chia nguyên, Undo `HistoryOp::Batch` trả về tọa độ cũ chính xác từng pixel.
  - Bỏ qua layer bị lock / layer rỗng đúng quy tắc, bảo toàn `mask_linked`.
- Journal replay trên `editor-headless`: **`0` divergences**; GUI: **`0` idle GPU uploads**.
