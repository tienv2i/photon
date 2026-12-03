# Kế hoạch Tối ưu Render & Live Preview Editor Canvas cho Ảnh Cỡ Lớn (8K–16K+)

- **Trạng thái**: Đã hoàn tất P1 + P2 + P3 (3-Tier Projection Cache) — 2026-12-03 (GPU Interactive Proxy / Fragment Shader giữ làm hướng mở rộng dài hạn)
- **Ngày lập**: 2026-12-03
- **Phạm vi**: `crates/apps/image-editor/{core,gui,protocol}` (`L3`) & `crates/components/comp-egui-viewport` (`L2`)
- **Mục tiêu cốt lõi**: Đạt **Live Preview mượt 60 FPS** (làm tới đâu thấy tới đó, tương tự **Krita Instant Preview** & **Photoshop Image Pyramid / Layer Projection**) trên ảnh siêu lớn (`8192×8192`, `16384×16384`, nhiều layer) mà vẫn giữ nguyên các bất biến kiến trúc của Photon (`L3 -> L2 -> L1`, `0%` GUI deps trong `editor-core`, `0` idle repaints, `0` alpha double-compositing, deterministic headless/export parity).

---

## 1. Phân tích Cơ chế Hiện tại & 5 Điểm nghẽn Gốc rễ

### 1.1 Luồng render hiện tại
1. `EditorDocument` lưu các raster layer dưới dạng sparse `256×256` CoW `TiledSurface` (`HashMap<TileCoord, TileEntry>` với `Arc<Vec<u8>>`), bọc trong `SharedDocumentStore` (`Arc<RwLock<...>>`).
2. Mỗi frame, UI thread (`canvas_stage.rs`) gọi `doc_store.write()` để `drain_all()` các `dirty_tiles`, xoá GPU tiles giao cắt trong `TiledViewportPool` (`512×512`), và gửi `OverviewJob` / `TileJob` sang 1 background thread duy nhất (`CompositorWorker`).
3. `CompositorWorker` giữ `doc_store.read()`, tính các `256×256` CPU composite tile trong `CpuCompositeCache` (mặc định `128 MiB` = `512` tiles), dựng `512×512` padded GPU tile hoặc `1024×1024` overview rồi gửi về UI thread qua `mpsc`.
4. UI thread upload tối đa `MAX_TILE_UPLOADS_PER_FRAME = 4` tiles/frame lên OpenGL (`glTexSubImage2D`) và vẽ qua `TiledViewportPool::paint_mutable_tiled_canvas`.

### 1.2 Các điểm nghẽn chí mạng khi ảnh lớn

| # | Điểm nghẽn | Vị trí mã nguồn | Tác động trên ảnh 8K–16K+ |
|---|---|---|---|
| **1** | **Overview & `LOD > 0` ép composite ở độ phân giải FULL (LOD 0)** | `editor-core/src/compositor.rs` (`composite_overview_region_rgba`, `build_padded_gpu_tile_rgba`) | Để dựng 1 tấm Overview `1024×1024` cho ảnh `16384×16384` (`4096` tiles = `1 GiB`), CPU bị ép composite toàn bộ 4096 tiles LOD 0. Với `cpu_tile_cache_mib = 128 MiB` (`512` tiles), xảy ra **cache thrashing 100%** ngay giữa 1 lần dựng Overview. Ở `lod = 3`, chỉ 1 GPU tile `512×512` kéo tới `256` CPU tiles LOD 0. |
| **2** | **UI Thread bị block cứng bởi `RwLock` + Worker đơn luồng + Không huỷ giữa chừng** | `editor-gui/src/compositor_worker.rs` (`worker_loop`), `editor-gui/src/components/canvas_stage.rs` (`sync_and_paint_tiled_canvas`) | Worker giữ `doc_store.read()` suốt thời gian composite (hàng trăm ms đến nhiều giây), trong khi UI thread gọi `doc_store.write()` mỗi frame để drain dirty tiles và khi thực hiện `MoveLayer`/chỉnh opacity. `latest_epoch` chỉ được check *sau khi* tính xong cả job. |
| **3** | **Inner loop composite tra `HashMap` & tính `f32` cho từng pixel** | `editor-core/src/blend.rs` (`composite_rect_layers`), `editor-core/src/tile.rs` (`get_pixel`), `editor-core/src/compositor.rs` (`sample_clamped_from_tiles`) | `65,536` lần hash/lookup cho mỗi tile `256×256` × số layer; `262,144`–`1,048,576` lần tra `HashMap` cho mỗi GPU tile `512×512`. Mọi pixel đều chuyển `f32`, chia `/ 255.0` và `/ out_a`, chưa có fast-path cho `BlendMode::Normal` opaque hay fixed-point integer. |
| **4** | **Invalidate xoá ngay GPU tile + Ưu tiên Overview trước Visible Tiles** | `editor-gui/src/components/canvas_stage.rs` (`invalidate_canvas_rect`), `editor-gui/src/compositor_worker.rs` (`worker_loop`) | Khi kéo layer/sửa nhẹ, GPU tile đang hiển thị bị xoá ngay -> vùng canvas bị nháy/rơi về Overview mờ. `OverviewJob` luôn chạy trước `TileJob`, khiến visible tiles ở viewport phải xếp hàng chờ. Ngoài ra `VecDeque::position()` trong LRU là $O(N)$. |
| **5** | **Upload cap cứng `4 tiles/frame`** | `comp-egui-viewport/src/tiled.rs` (`MAX_TILE_UPLOADS_PER_FRAME`) | Màn hình 2K/4K ở zoom 100% cần 16–30 GPU tiles -> tốn 4–8 frame mới cập nhật xong dù CPU đã tính xong. |

---

## 2. Lộ trình Triển khai theo 3 Giai đoạn

### Giai đoạn P1 — Quick Wins: Xoá hoàn toàn UI Stall, Chống nháy & Tăng tốc CPU 10×–20×
*Ưu tiên triển khai đầu tiên: rủi ro thấp, không đổi định dạng file/protocol, giải quyết 80–90% cảm giác lag ngay lập tức.*

1. **Lock-free `RenderSnapshot` (cắt `RwLock` contention)**
   - Tạo struct `DocumentRenderSnapshot` trong `editor-core` chứa kích thước canvas, `background`, `structural_generation`, `doc_revision`, và `Vec<LayerRenderSnapshot>` (metadata + clone `HashMap<TileCoord, TileEntry>` chỉ tăng refcount `Arc`, **0 byte pixel bị copy**).
   - `CompositorWorker` chỉ giữ `doc_store.read()` trong `< 0.1 ms` để tạo snapshot, sau đó **nhả lock ngay** trước khi bắt đầu composite.
   - Đổi `canvas_stage.rs`: chỉ lấy `doc_store.write()` khi thực sự có `dirty_tiles` (kiểm tra cờ atomic `has_dirty_tiles: AtomicBool` hoặc revision trước, tránh lấy write lock ở frame rảnh).
2. **Cooperative Cancellation**
   - Truyền `&AtomicU64` (`latest_epoch`) + `start_epoch` vào `build_padded_gpu_tile_rgba` và `composite_overview_region_rgba`.
   - Kiểm tra epoch trước mỗi CPU tile `256×256` -> nếu người dùng đang kéo chuột/slider sang bước mới, huỷ job cũ trong `< 1 ms`.
3. **Tối ưu lõi Composite & Tile Assembly (`blend.rs`, `compositor.rs`)**
   - Viết lại `composite_rect_layers` theo hướng **tile-aligned blitting**: với mỗi output tile `256×256`, tính trước tập nhỏ (tối đa 4) source tiles giao cắt của layer + mask + clip_base **bên ngoài vòng lặp pixel**, lấy raw `&[u8]` slice và duyệt theo scanline. Xoá 100% `HashMap` lookup khỏi vòng lặp pixel.
   - Thêm fast-path cho `BlendMode::Normal`:
     - `opacity == 1.0`, không mask/clip, `src[3] == 255` -> ghi đè trực tiếp (`copy_from_slice` cho cả dải pixel đục).
     - `dst[3] == 0` -> ghi trực tiếp không cần tính blend.
     - Dùng số học nguyên fixed-point `u16`/`u32` (kiểm chứng sai số `<= 1/255` so với W3C reference, hoặc giữ premultiplied nội bộ trong tile rồi unpremultiply 1 lần).
   - Viết lại `build_padded_gpu_tile_rgba` (đặc biệt `lod == 0`): copy theo từng đoạn hàng (`copy_from_slice`) từ từng CPU tile giao cắt thay vì gọi `sample_clamped_from_tiles` cho từng pixel.
   - Chuyển LRU của `CpuCompositeCache` và `TiledViewportPool` từ `VecDeque::position()` $O(N)$ sang LRU $O(1)$ (hoặc timestamp/generation-stamped).
4. **Keep-Stale-Until-Ready & Đảo ưu tiên Queue (`tiled.rs`, `canvas_stage.rs`, `compositor_worker.rs`)**
   - Trong `TiledViewportPool`: thêm trạng thái `stale: bool` trên `CachedGpuTile`. Khi `invalidate_canvas_rect`, **không xoá** GPU tile mà chỉ đánh dấu `stale = true`. `paint_mutable_tiled_canvas` vẫn vẽ tile cũ (không rơi về Overview mờ / không nháy chớp) đồng thời đưa tile `stale` vào danh sách cần recomposite (`missing_visible_tiles` / `stale_visible_tiles`). Khi tile mới xong, ghi đè in-place bằng `glTexSubImage2D` và đặt `stale = false`.
   - Trong `CompositorWorker`: **Visible `TileJob` luôn chạy trước `OverviewJob`** khi đang ở mức zoom chi tiết (`active_lod < overview_lod`), chỉ ưu tiên `OverviewJob` trước khi đang xem ở mức `overview_lod` hoặc chưa có Overview nào.
   - Đổi giới hạn upload mỗi frame từ cứng `4 tiles` sang **time-budgeted upload** (ví dụ tối đa `<= 3 ms` hoặc tối đa `12` tiles/frame khi nhiều tile đã sẵn sàng).

---

### Giai đoạn P2 — Krita-style Instant Preview: Mipmap Tile Pyramid & Đa luồng (`rayon`)
*Giải quyết triệt để bài toán ảnh siêu lớn 8K–16K+ khi zoom out / fit-to-view / live edit.*

1. **Song song hoá Tile Compositing (`rayon`)**
   - Thêm `rayon` vào `editor-core` (hoặc `editor-gui` worker pool).
   - Trong `CompositorWorker`: gom batch các visible tiles cần dựng (hoặc các CPU tiles thiếu của 1 GPU tile / 1 vùng dirty) và composite song song trên nhiều lõi CPU, sau đó nạp kết quả vào `CpuCompositeCache`.
2. **Mipmap Tile Pyramid cho `TiledSurface` / `editor-core`**
   - Mỗi layer (hoặc một cấu trúc `LayerMipPyramid` gắn với `content_revision` của từng tile) duy trì các mức giảm độ phân giải theo tile:
     - `LOD 0`: `1:1` (nguồn sự thật hiện tại, `256×256`).
     - `LOD 1`: `1:2`, `LOD 2`: `1:4`, `LOD 3`: `1:8`, ..., tối đa đến khi phủ vừa `OVERVIEW_MAX_SIDE_PX` (`1024 px`).
   - **Cập nhật lười (Lazy) & Cục bộ (Incremental)**:
     - Chỉ build các mức `LOD > 0` khi viewport thực sự yêu cầu mức LOD đó.
     - Khi 1 tile ở `LOD 0` thay đổi (do vẽ/edit), chỉ đánh dấu dirty và cập nhật đúng 1 tile cha ở `LOD 1`, 1 tile ông ở `LOD 2`... (chi phí tăng thêm tổng cộng `<= 1/3` bộ nhớ tile và cực kỳ nhỏ về CPU).
   - **LOD-Native Compositing**:
     - Khi viewport đang ở `active_lod = k` (`k > 0`), `CpuCompositeCache` key theo `(DocumentId, lod, TileCoord)` và `composite_rect_layers` **blend trực tiếp từ các layer tile ở `LOD k`**!
     - Với ảnh `16384×16384` ở Fit-to-View (`LOD 3`), số tile cần blend giảm từ `4096` xuống còn **`16` tiles** (**nhanh hơn 64×–256×**).
     - `Overview` đọc trực tiếp từ mức LOD thấp nhất -> hoàn thành trong `< 1 ms`, xoá hoàn toàn hiện tượng cache thrashing.
3. **Chiến lược Live Preview 2 pha (Interactive -> Idle Refine)**
   - **Pha Interactive** (khi đang kéo `MoveLayer`, kéo thanh Opacity, vẽ brush): chỉ đẩy yêu cầu composite cho **visible tiles tại `active_lod`**. Trì hoãn cập nhật các tile ngoài viewport và trì hoãn đồng bộ các mức LOD khác (hoặc Overview nếu đang zoom sâu).
   - **Pha Idle / Commit** (khi thả chuột): tự động cập nhật phần còn lại ở nền (Overview, prefetch ring, các mức LOD khác) mà không làm gián đoạn tương tác.

---

### Giai đoạn P3 — Multi-Layer 50+ Layers & Interactive Tools mượt như Photoshop
*Phục vụ các file thiết kế nhiều layer phức tạp và giai đoạn mở rộng công cụ vẽ/biến đổi (T7: Brush, Transform, Filters).*

1. **3-Tier Layer Stack Projection Cache (`Below` + `Active` + `Above`)**
   - Khi người dùng bắt đầu thao tác trên `active_layer_id` (di chuyển, chỉnh opacity/blend mode, hoặc vẽ):
     - Cache 2 tầng composite sẵn theo tile (tại `active_lod`):
       - `below_cache`: kết quả composite toàn bộ các layer *bên dưới* `active_layer` (kèm `canvas_bg`).
       - `above_cache`: kết quả composite toàn bộ các layer *bên trên* `active_layer` (nếu có; tách riêng nếu không có clipping phụ thuộc).
     - Trong suốt thao tác live, mỗi bước thay đổi chỉ cần composite **3 tầng** (`below` + `active` + `above`) thay vì duyệt lại toàn bộ `N` layer (với file 50 layer -> giảm công việc thêm **~15×**).
   - Lưu ý xử lý đúng biên `clipped_to_below`: nếu `active_layer` là clip base có các child đang clip vào nó, gom nhóm `[active + clipped children]` vào tầng giữa.
2. **GPU Interactive Proxy cho Move / Transform / Opacity (`eframe/glow`)**
   - Khi đang kéo `MoveLayer` hoặc `Opacity` trên layer lớn: thay vì round-trip qua CPU compositor ở mỗi pixel di chuyển chuột, vẽ trực tiếp 3 tầng (`below`, `active` tại offset/alpha mới, `above`) trên GPU -> đạt **60–120 FPS cứng tuyệt đối** bất kể kích thước ảnh. Khi nhả chuột (gesture commit), đồng bộ lại vào `EditorDocument` & CPU cache.
3. **(Dài hạn) GPU Viewport Compositor trên `glow`**
   - Nếu sau này thêm nhiều Adjustment Layers / Live Filters (Gaussian Blur, Curves, Color Balance) hoặc cọ kích thước lớn, có thể dùng OpenGL Fragment Shader trong `editor-gui` để composite các visible tiles trực tiếp trên GPU, trong khi giữ nguyên `editor-core` CPU compositor làm nguồn chân lý cho `editor-headless`, replay và export.

---

## 3. Phạm vi Tệp Dự kiến Chạm

| Giai đoạn | Crate | Tệp dự kiến sửa / thêm |
|---|---|---|
| **P1** | `editor-core` | `src/document.rs` (snapshot + dirty flag), `src/blend.rs` (tile-aligned blitting + fast-paths), `src/compositor.rs` (copy theo hàng + cooperative cancel + LRU $O(1)$) |
| **P1** | `comp-egui-viewport` | `src/tiled.rs` (`stale` flag trên `CachedGpuTile`, `invalidate_canvas_rect` giữ tile cũ, LRU $O(1)$, upload time-budget) |
| **P1** | `editor-gui` | `src/compositor_worker.rs` (dùng snapshot, nhả lock ngay, ưu tiên Visible Tiles trước Overview), `src/components/canvas_stage.rs` (đồng bộ stale tiles + tránh `write()` lock khi không dirty) |
| **P2** | `editor-core` | `Cargo.toml` (`rayon`), `src/tile.rs` / `src/pyramid.rs` (mới: Mipmap Tile Pyramid), `src/compositor.rs` (LOD-native composite & `CpuCompositeCache` keyed by `lod`) |
| **P2** | `editor-gui` | `src/compositor_worker.rs` (batch parallel tile jobs + 2-phase interactive/idle scheduling) |
| **P3** | `editor-core` | `src/compositor.rs` (3-tier projection cache `below`/`active`/`above`) |
| **P3** | `editor-gui` | `src/components/canvas_stage.rs` (GPU interactive preview cho `MoveLayer` / `Opacity`) |

---

## 4. Kế hoạch Kiểm chứng & Tiêu chí Nghiệm thu

### 4.1 Benchmark định lượng (bổ sung script hoặc unit bench)
Chạy đo trên 3 kịch bản chuẩn (`4096×4096`, `8192×8192`, `16384×16384`, 10–30 layers):
- **Mở file & hiện Overview lần đầu**: mục tiêu `< 100 ms` (P2) thay vì nhiều giây.
- **Pan / Zoom trên ảnh 16K**: UI frame time `p95 <= 16.6 ms` (60 FPS), **0 lần block UI thread** bởi `RwLock`.
- **Live MoveLayer & Live Opacity trên ảnh 8K/16K**:
  - Không nháy/rơi về Overview mờ (0 frame blank/blurry flash).
  - Frame time `p95 <= 16.6 ms` (mượt live preview).
- **Idle discipline**: `0` idle repaints và `0` idle GPU uploads khi canvas đứng yên.

### 4.2 Cổng kiểm tra bắt buộc sau mỗi giai đoạn
1. **Parity & Determinism**: golden test so sánh pixel output của `blend.rs` mới (tile-aligned + fast-paths) với reference W3C straight-RGBA8 hiện tại (đảm bảo `0` sai lệch hoặc `<= 1` LSB cho fixed-point, và `0` divergence giữa GUI và `editor-headless`).
2. **Dependency & Quality Gate**: `just check` (`scripts/check_deps.py`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`).
3. **E2E Editor**: `just build editor --with-headless && python3 scripts/verify_phase9_editor.py`.
