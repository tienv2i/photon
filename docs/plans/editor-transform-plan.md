# Kế hoạch Thiết kế & Triển khai Hệ thống Transform cho Photon Editor

- **Trạng thái**: ✅ Đã triển khai hoàn tất Pha 1 + Pha 2 + Pha 3 (`0.1.9-dev` — Rigid Flip/Rotate, Affine Free/Scale/Rotate/Skew, Projective Distort/Perspective, Non-linear 3×3 Bicubic Bézier Mesh `Warp` + 7 presets, Selection Cutout, Snap/Distance Guides, Crop-style X/Y/W/H/Ratio).
- **Ngày lập**: 2026-12-03
- **Phạm vi**: `crates/apps/image-editor/{protocol,core,cli,gui}` (`L3`) · tham chiếu L2 `comp-image` / `comp-egui-kit` / `comp-egui-viewport`
- **Mục tiêu cốt lõi**: Xây dựng hệ thống **Transform** chuẩn Photoshop (Rigid Flip/Rotate, Free Transform `Ctrl+T`, Affine Scale/Rotate/Skew, Projective Distort/Perspective, Warp, Transform Selection, Image Rotation) trên kiến trúc **Sparse `256×256` CoW `TiledSurface`/`TiledMask`**, bảo toàn **6-crate isolation**, **`0` idle GPU uploads**, **live preview mượt**, và **`0` divergences** khi replay trên `editor-headless`.

---

## 1. Hiện trạng Mã nguồn (Đã kiểm chứng)

| Thành phần | Trạng thái hiện tại | Vị trí mã nguồn |
|---|---|---|
| Tịnh tiến Layer / Mask / Vùng chọn | Đã có (`MoveLayer`, `MoveLayerMask`, `MoveSelectedPixels` kèm `gesture_id` & snap) | [`editor-protocol/src/lib.rs`](../../crates/apps/image-editor/protocol/src/lib.rs#L731-L902), [`canvas_stage.rs`](../../crates/apps/image-editor/gui/src/components/canvas_stage.rs#L69-L85) |
| Fit Layer vào Canvas | Đã có (`FitLayerToCanvas`, nội suy bilinear premultiplied-alpha-safe, ghi `HistoryOp::ReplaceLayerSurface`) | [`editor-core/src/lib.rs`](../../crates/apps/image-editor/core/src/lib.rs#L2356-L2401), [`L2648-L2711`](../../crates/apps/image-editor/core/src/lib.rs#L2648-L2711) |
| Đổi kích thước / Crop toàn tài liệu | Đã có (`ResizeCanvas`, `ResizeImage`, `CropCanvas`, `CropToSelection`, `EditorResample`) | [`editor-protocol/src/lib.rs`](../../crates/apps/image-editor/protocol/src/lib.rs#L39-L68), [`L800-L947`](../../crates/apps/image-editor/protocol/src/lib.rs#L800-L947) |
| L2 Transform ở `comp-image` | Mới chỉ có `EditTransform` (xoay `90°`, `FlipH`, `FlipV`, `Crop`, `Resize`, `ResizePad` cho Viewer) | [`comp-image/src/edit.rs`](../../crates/components/comp-image/src/edit.rs#L68-L95) |
| Interactive Transform (`Ctrl+T`), Rotate góc bất kỳ, Skew, Distort, Perspective, Warp, Transform Selection, Image Rotation | **Chưa có** (`Ctrl+T` và `Ctrl+Shift+T` hiện chưa bị chiếm phím tắt trong `editor-gui/src/main.rs`) | [`top_bar.rs`](../../crates/apps/image-editor/gui/src/components/top_bar.rs#L1019-L1220), [`main.rs`](../../crates/apps/image-editor/gui/src/main.rs#L1369-L1790) |

---

## 2. Phân loại Đầy đủ các Kiểu Transform chuẩn Photoshop

### 2.1 Nhóm A — Quick Rigid (Hoán vị lưới pixel, không nội suy / lossless)
- `Flip Horizontal`, `Flip Vertical`
- `Rotate 180°`, `Rotate 90° Clockwise`, `Rotate 90° Counter Clockwise`
- **Đặc tính**: Chỉ hoán vị tọa độ pixel (và hoán đổi trục tile), **0% mất nét / làm mờ**, thực thi tức thì trên `TiledSurface` và `TiledMask`.

### 2.2 Nhóm B — 2D Affine (`3×2` ma trận, 6 DOF — bảo toàn tính song song)
- **Scale**: Kéo 4 góc (giữ tỷ lệ hoặc tự do), kéo 4 cạnh (1 trục), giữ `Alt` để co giãn đối xứng qua **Reference Point**.
- **Rotate**: Kéo ngoài khung bao để xoay quanh Reference Point (`Shift` snap `15°`).
- **Skew**: Kéo cạnh ngang/dọc làm nghiêng theo trục X hoặc Y (các cạnh đối vẫn song song).
- **Free Transform (`Ctrl+T`)**: Chế độ hợp nhất đổi hành vi theo vùng con trỏ & phím bổ trợ:
  - Kéo góc/cạnh: **Scale**
  - Con trỏ ngoài góc: **Rotate**
  - `Ctrl + kéo góc`: **Distort**
  - `Ctrl + Shift + kéo cạnh`: **Skew** theo trục cạnh
  - `Ctrl + Alt + Shift + kéo góc`: **Perspective**
  - `Alt + kéo`: lấy Reference Point làm tâm đối xứng
  - **Tool Options Bar**: `Reference Point (9-point grid)`, `X`, `Y`, `W` (% / px + khóa tỷ lệ), `H`, `Angle (°)`, `Skew H (°)`, `Skew V (°)`, `Interpolation` (`EditorResample`), nút `Commit (Enter)` / `Cancel (Esc)` / chuyển nhanh chế độ Warp.

### 2.3 Nhóm C — Projective / Homography (`3×3` ma trận, 8 DOF — 4 góc tự do)
- **Distort**: Kéo 4 góc độc lập thành tứ giác lồi bất kỳ (không còn giữ tính song song).
- **Perspective**: Kéo 1 góc thì góc kề trên cạnh tương ứng dịch chuyển đối xứng ngược chiều quanh tâm cạnh, giữ trục đối xứng phối cảnh 1-point.

### 2.4 Nhóm D — Non-linear Mesh / Cage Deformation
- **Warp**: Biến dạng phi tuyến qua **Bicubic Bézier Patch** (lưới mặc định `3×3` với 16 control points + tangent handles; mở rộng lưới `N×M` / Split Warp và các presets như *Arc, Arch, Bulge, Flag, Wave, Fish, Twist*).
- **Nâng cao ngoài lõi cơ bản (Backlog dài hạn)**: *Content-Aware Scale*, *Puppet Warp* (Delaunay/ARAP mesh), *Perspective Warp* (đa mặt phẳng nối cạnh).

### 2.5 Nhóm E — Phạm vi Tác động & Lệnh Phụ trợ
- **Transform Again (`Ctrl+Shift+T`)**: Áp lại phép biến đổi gần nhất (kèm tùy chọn nhân bản khi giữ `Alt` trong thao tác lại).
- **Transform Selection (`Select > Transform Selection`)**: Biến đổi trực tiếp `SelectionMask` (không chạm pixel của layer).
- **Image Rotation (`Image > Image Rotation ▸`)**: Xoay `180°`, `90° CW/CCW`, góc bất kỳ (`Arbitrary`), hoặc `Flip Canvas Horizontal/Vertical` cho **toàn bộ document** (canvas size, tất cả layer, mask, guides, selection) trong 1 bước Undo nguyên tử.

---

## 3. Ràng buộc Kiến trúc & Nguyên tắc Kỹ thuật tại Photon

### 3.1 Không làm mờ tích lũy & Live Preview Non-Destructive
- Trong suốt phiên `Ctrl+T` (trước khi bấm `Enter`), **tuyệt đối không** ghi đè `TiledSurface` ở mỗi frame kéo chuột (tránh lag CPU và tránh mất nét do resample nhiều lần).
- Giữ nguồn bất biến ban đầu (`Arc` snapshot của `TiledSurface` / `TiledMask` / `SelectionMask`) và duy trì trạng thái nháp `TransformSession` ở GUI/preview.
- **Live Preview**:
  - Đối với `Affine` / `Homography` / `Warp`: dựng preview ở độ phân giải viewport (`TileMipCache` LOD phù hợp hoặc GPU textured mesh/quad) trong `canvas_stage.rs` / `CompositorWorker` (có `CancelToken` và `0` idle uploads khi chuột đứng yên).
  - Chỉ khi bấm `Enter` (Commit), phát **1 `EditorCommand` tất định** xuống `editor-core`; bấm `Esc` (Cancel) hủy phiên nháp với `0` byte pixel thay đổi.

### 3.2 Toán học Nội suy & Bảo toàn Alpha
- **Inverse Mapping**: Lặp qua pixel đích `(dx, dy)`, ánh xạ ngược $M^{-1}(dx, dy) \rightarrow (sx, sy)$ để không bao giờ bỏ sót lỗ hổng pixel.
- **Premultiplied-Alpha-Safe Interpolation**: Mở rộng kỹ thuật đang có ở `resize_rgba8_bilinear` (`editor-core/src/lib.rs`) cho mọi nhân lọc trong `EditorResample` (`Nearest`, `Bilinear`, `Bicubic`, `Lanczos`), tránh viền tối quanh biên trong suốt.
- **Mipmap Pre-filtering khi thu nhỏ mạnh**: Tận dụng `TileMipCache` (`crates/apps/image-editor/core/src/pyramid.rs`) khi hệ số thu nhỏ cục bộ `< 0.5×` để triệt tiêu moiré/aliasing và tăng tốc tính toán.
- **Kiểm tra suy biến Homography**: Với `Distort`/`Perspective`, kiểm tra tứ giác đích là tứ giác lồi, không tự cắt và định thức $3\times 3$ khác 0 trước khi tính $M^{-1}$.

### 3.3 Tương thích Sparse `256×256` CoW `TiledSurface`
- Không cấp phát buffer toàn canvas (`16K×16K`).
- Chiếu bounding box nguồn `bounds_px` qua phép biến đổi thuận để tìm **AABB đích** `[dx0, dy0, dx1, dy1]` (cho phép tọa độ âm ngoài canvas).
- Chia AABB đích theo lưới `TileCoord(tx, ty)` (`256×256`), xử lý song song bằng `rayon`, và tự động bỏ qua tile toàn `alpha == 0` để giữ nguyên mật độ bộ nhớ thưa.

### 3.4 Tương tác với Selection, Layer Mask, Multi-Layer & Lock
- **Active `SelectionMask` (khi edit `Pixels`)**: Tự động tách vùng được chọn thành *floating buffer* (xóa phần gốc trong vùng chọn trên layer), biến đổi cả pixel nổi lẫn `SelectionMask`, rồi ghép lại khi commit trong một `HistoryOp::Batch` duy nhất.
- **Mask & `mask_linked`**:
  - `Pixels` + `mask_linked == true` $\rightarrow$ biến đổi đồng thời cả `TiledSurface` và `TiledMask` theo cùng ma trận/mesh.
  - `Pixels` + `mask_linked == false` $\rightarrow$ chỉ biến đổi `TiledSurface`.
  - `LayerEditTarget::Mask` $\rightarrow$ chỉ biến đổi `TiledMask` (`HistoryOp::ReplaceLayerMask`).
- **Multi-Layer (`selected_layer_ids`)**: Tính hợp bounding box chung của các layer hợp lệ, chia sẻ chung Reference Point và commit bằng `HistoryOp::Batch`.
- **Layer bị Lock (`locked == true`) hoặc rỗng (`bounds_px == None`)**: Từ chối thao tác kèm lỗi/trạng thái disabled rõ ràng.

### 3.5 Determinism, Headless Replay & Menu Completeness
- `EditorCommand` chỉ mang tham số hình học thuần túy (loại biến đổi, ma trận / 4 góc / lưới control points, pivot, `EditorResample`, target layers/selection) — **0 payload pixel** trong IPC/Journal, đảm bảo `editor-headless` replay ra kết quả **khớp từng pixel (`0` divergences)**.
- Theo quy tắc **Menu Completeness** (`crates/apps/image-editor/AGENTS.md`), mọi tính năng hoàn thiện phải có mặt đầy đủ trên menu `Edit` (`Free Transform`, `Transform ▸`, `Transform Again`), `Select` (`Transform Selection`), và `Image` (`Image Rotation ▸`) kèm phím tắt đồng bộ.

---

## 4. Lộ trình Triển khai Đề xuất (3 Pha)

### Pha 1 — Rigid Flip/Rotate + Affine Core + Free Transform (`Ctrl+T`)
1. **Protocol (`editor-protocol`)**:
   - Thêm enum `QuickTransformKind` (`Rotate90Cw`, `Rotate90Ccw`, `Rotate180`, `FlipHorizontal`, `FlipVertical`), `TransformTargetKind` (`ActiveSelectionOrLayer`, `SelectionOnly`), `TransformSpec` (`Affine { matrix: [f64; 6] }` ...).
   - Thêm command `QuickTransformLayer`, `CommitAffineTransform`, `CommitTransformSelection` (replayable, `0` pixel payload).
2. **Core (`editor-core`)**:
   - Cài đặt thuật toán lossless `90° / 180° / Flip` trực tiếp trên `TiledSurface` & `TiledMask`.
   - Cài đặt inverse affine sampler (premultiplied-alpha-safe `Nearest`/`Bilinear`/`Bicubic`/`Lanczos`, hỗ trợ LOD mip khi thu nhỏ, `rayon` per-tile, trim tile trong suốt).
   - Hỗ trợ `mask_linked`, `LayerEditTarget::Mask`, `selected_layer_ids`, và floating selection `HistoryOp::Batch`.
3. **GUI (`editor-gui`)**:
   - Thêm `TransformSession` ở `canvas_stage.rs`: khung bao 8 handles, vùng xoay ngoài góc, Reference Point 9 điểm (kéo tự do + `Alt`), `Shift` snap `15°` / giữ tỉ lệ, snap cạnh/tâm vào Guides/Grid/Canvas, `Enter` commit / `Esc` cancel.
   - Bổ sung UI nhập số trong Tool Options (`right_panels.rs`), `last_transform` cho `Ctrl+Shift+T`, và nối đủ menu trong `top_bar.rs`.

### Pha 2 — Projective (`Distort`, `Perspective`) + `Image > Image Rotation`
1. **Protocol & Core**:
   - Mở rộng `TransformSpec::Homography { dst_quad: [[f64; 2]; 4] }` + bộ giải 8×8 Homography và kiểm tra tứ giác lồi.
   - Thêm `RotateImageDocument` / `FlipImageDocument` cho toàn document (`canvas_width/height`, toàn bộ layers/masks, `guides`, `selection`).
2. **GUI**:
   - Hỗ trợ `Ctrl+kéo` (Distort), `Ctrl+Shift+kéo` (Skew), `Ctrl+Alt+Shift+kéo` (Perspective) ngay trong Free Transform + submenu riêng `Edit > Transform > Skew / Distort / Perspective` và `Image > Image Rotation ▸`.

### Pha 3 — Non-linear `Warp` (Bicubic Bézier Mesh + Presets)
1. **Protocol & Core**:
   - Mở rộng `TransformSpec::MeshWarp` (lưới control points + tangent handles / grid `N×M`), rasterization/inverse mapping ổn định trên `TiledSurface`/`TiledMask`.
2. **GUI**:
   - Overlay lưới Bézier + tangent handles tương tác trên canvas, nút chuyển đổi qua lại giữa Free Transform và Warp trên Tool Options, kèm bộ Warp Presets cơ bản.

---

## 5. Tiêu chí Kiểm chứng (Khi triển khai)

- `just check` **PASS 4/4** (`check_deps.py`, `fmt`, `clippy -D warnings`, `cargo test --workspace`).
- Unit tests trong `editor-core`:
  - `Flip H/V` & `Rotate 90°×4` quay về đúng từng byte ban đầu (`0` pixel sai lệch).
  - `Affine` / `Homography` giữ nguyên alpha sạch (không viền đen ở biên trong suốt), xử lý đúng tọa độ âm và `mask_linked`.
  - Floating selection transform + Undo/Redo khôi phục đúng cả pixel lẫn `SelectionMask`.
  - Journal replay giữa GUI và `editor-headless` đạt **`0` divergences**.
- Kiểm chứng E2E trên GUI (`verify_phase9_editor.py` + test kịch bản Transform): `0` idle GPU uploads, `0` pan/zoom recomposites, preview mượt trong khi kéo.
