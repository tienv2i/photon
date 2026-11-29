# Post-Phase 9 Backlog — Verified Bugs & L1 Framework Roadmap

> **Trạng thái**: Đã kiểm chứng trực tiếp trên mã nguồn (`2026-11-29`). **Mục #1 và #2 đã được sửa và kiểm chứng hoàn tất trong Phase 9E (`0.1.6-dev`)**; **mục #3 đã có lớp giao tiếp tiến trình con sơ bộ (`fw-shell::child`, `fw-ipc`) ở `photon-framework` trong Phase 10.3**, phần supervisor policy đầy đủ giữ trong backlog chờ RFC ở phase kế tiếp.

---

## 1. [RESOLVED in `0.1.6-dev`] Scroll Zoom ở Canvas lúc nhanh lúc chậm, phóng to quá nhanh & khó điều khiển

> **Đã xử lý (Phase 9E / `0.1.6-dev`)**: Bổ sung `raw_wheel_scroll_y` + `compute_scroll_zoom_factor` dùng logarit trên `Event::MouseWheel` (0 decay) & `zoom_delta()` tại `crates/components/comp-egui-viewport/src/lib.rs`, áp dụng đồng bộ cho cả `image-viewer` (`Single`/`Dual`/`Vertical`) và `image-editor`, kèm unit test bất biến theo FPS (`scroll_zoom_factor_is_fps_and_event_granularity_invariant`).

### Phạm vi ảnh hưởng
- **Image Viewer**: [`crates/apps/image-viewer/gui/src/components/canvas_stage.rs`](../../crates/apps/image-viewer/gui/src/components/canvas_stage.rs) (`L213-L220` Vertical mode, `L451-L465` Single/Dual mode)
- **Image Editor**: [`crates/apps/image-editor/gui/src/components/canvas_stage.rs`](../../crates/apps/image-editor/gui/src/components/canvas_stage.rs) (`handle_canvas_input`)

### Nguyên nhân gốc đã kiểm chứng
Cả Viewer và Editor đều đang đọc `i.smooth_scroll_delta.y` rồi **chỉ xét dấu** để nhân với một hệ số cố định (`1.1` ở Viewer, `1.12` ở Editor) trên **mỗi frame** có `scroll_y.abs() > 0.5`:
```rust
let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
if scroll_y.abs() > 0.5 {
    let factor = if scroll_y > 0.0 { 1.1 } else { 1.0 / 1.1 };
    ...
}
```
- `egui` tạo `smooth_scroll_delta` bằng bộ lọc suy giảm (exponential decay) trải dài qua **nhiều frame liên tiếp** cho chỉ 1 nấc lăn chuột.
- Việc nhân cố định `1.1` / `1.12` trên từng frame decay khiến:
  1. 1 nấc bánh xe chuột có thể kích hoạt 6–12 lần nhân liên tiếp (`1.1^8 ≈ 2.14×`, `1.12^10 ≈ 3.1×`) -> phóng to quá nhanh, khó kiểm soát.
  2. Tốc độ zoom phụ thuộc trực tiếp vào refresh rate / FPS tức thời (60Hz vs 120Hz/144Hz hay khi tải nặng) -> cảm giác **lúc nhanh lúc chậm**.
  3. Trên Viewer, `ViewerCommand::ZoomBy` đi qua async core dispatch nên còn bị cộng dồn nhiều lệnh nối tiếp trong 1 cú lăn.

### Phương án sửa đề xuất (chuẩn hoá tại L2 `comp-egui-viewport`)
1. Đưa helper dùng chung `compute_scroll_zoom_factor(raw_scroll_y: f32, pinch_zoom_delta: f32) -> Option<f32>` vào `comp-egui-viewport` để cả Viewer và Editor dùng chung 1 đường cong zoom nhất quán:
   - Đọc `i.raw_scroll_delta.y` (hoặc `Event::MouseWheel` theo `MouseWheelUnit::Line` / `Point`) thay vì `smooth_scroll_delta.y`.
   - Tính hệ số tỷ lệ trên thang log (độc lập hoàn toàn với FPS):
     - `step = (raw_scroll_y / PX_PER_STEP).clamp(-MAX_STEP, MAX_STEP)` (ví dụ `1` nấc chuột ~ `1.12×`, touchpad mượt liên tục).
     - `factor = BASE_STEP.powf(step)` (kết hợp thêm `i.zoom_delta()` cho pinch-to-zoom).
2. Áp dụng thống nhất cho `image-viewer` (Single/Dual/Vertical) và `image-editor` (zoom quanh tâm con trỏ).
3. Bổ sung unit test xác nhận: 1 nấc chuột rời rạc hoặc tổng `N` sự kiện touchpad chia nhỏ đều cho ra cùng một tổng hệ số zoom (invariant theo FPS).

---

## 2. [RESOLVED in `0.1.6-dev`] Filmstrip và hai nút Back/Next lớn bị chồng nhau ở Image Viewer

> **Đã xử lý (Phase 9E / `0.1.6-dev`)**: Bổ sung `edge_nav_max_bottom_y` trong `CanvasStageCtx` (`image-viewer/gui/src/main.rs` + `canvas_stage.rs::compute_edge_nav_zones`) tách biệt với `fit_bottom_inset_pt` để kẹp cạnh dưới `left_zone`/`right_zone` không vượt quá mép trên của khung Filmstrip ở cả Overlay lẫn Docked, kèm unit test hình học `edge_nav_zones_never_overlap_overlay_or_docked_filmstrip`.

### Phạm vi ảnh hưởng
- [`crates/apps/image-viewer/gui/src/main.rs`](../../crates/apps/image-viewer/gui/src/main.rs) (`L1956-L1961`)
- [`crates/apps/image-viewer/gui/src/components/canvas_stage.rs`](../../crates/apps/image-viewer/gui/src/components/canvas_stage.rs) (`L953-L1021`)
- [`crates/apps/image-viewer/gui/src/components/filmstrip.rs`](../../crates/apps/image-viewer/gui/src/components/filmstrip.rs) (`filmstrip_overlay_rect`)

### Nguyên nhân gốc đã kiểm chứng
1. Trong `main.rs` (`L1957-L1961`):
   ```rust
   let fit_bottom_inset_pt = if self.prefs.show_filmstrip && !filmstrip_overlay {
       2.0
   } else {
       DesignTokens::STATUSBAR_HEIGHT + 2.0
   };
   ```
   Khi Filmstrip đang hiển thị ở chế độ **Overlay** (`self.prefs.show_filmstrip && filmstrip_overlay`), `fit_bottom_inset_pt` chỉ trừ `STATUSBAR_HEIGHT + 2.0` mà **không tính chiều cao của `overlay_filmstrip_rect`**.
2. Trong `canvas_stage.rs` (`L958-L975`), hai nút edge navigation lớn (`canvas-prev`, `canvas-next`) tính cạnh dưới bằng:
   ```rust
   let edge_bot = (canvas_rect.bottom() - (fit_bottom_inset_pt - 2.0).max(0.0)).max(edge_top);
   ```
   Do đó `left_zone` và `right_zone` kéo dài xuyên xuống đè lên khung Filmstrip overlay, gây xung đột thị giác và chiếm hit-test ở hai mép trái/phải của Filmstrip.

### Yêu cầu bất biến & phương án sửa
- **Bất biến bắt buộc**: Chiều cao (cạnh dưới `bottom`) của hai nút Back/Next lớn (`left_zone`, `right_zone`) **tuyệt đối không được vượt qua mép trên (`top`) của khung Filmstrip** trong mọi chế độ (cả Docked lẫn Overlay).
- **Cách sửa**:
  1. Truyền thêm `edge_nav_max_bottom_y: Option<f32>` (tính từ `overlay_filmstrip_rect.map(|r| r.top())`) vào `CanvasStageCtx` — tách biệt với `fit_bottom_inset_pt` để không làm đổi hành vi fit-to-window của ảnh khi filmstrip là overlay.
  2. Trong `canvas_stage.rs`, clamp:
     ```rust
     let mut edge_bot = (canvas_rect.bottom() - (fit_bottom_inset_pt - 2.0).max(0.0)).max(edge_top);
     if let Some(limit_y) = edge_nav_max_bottom_y {
         edge_bot = edge_bot.min(limit_y).max(edge_top);
     }
     ```
  3. Bổ sung unit test hình học xác nhận `left_zone.bottom() <= filmstrip_rect.top()` và `right_zone.bottom() <= filmstrip_rect.top()`.

---

## 3. [ARCHITECTURE — Major L1 Change] Cơ chế Quản lý Child Process & Cross-System Flow Control ở Tầng Framework (`L1`)

### Bối cảnh & hiện trạng đã kiểm chứng
Hiện tại tầng L1 (`crates/framework/fw-*`) mới cung cấp:
- `fw-shell`: `LaunchLock` (`flock`), `InstanceRecord` (`instance.json`), `InstanceRegistrationGuard` (quản lý danh tính & dọn socket của chính tiến trình hiện tại).
- `fw-ipc`: kênh request/response + event stream trên Unix socket giữa CLI/peer và 1 host.
- `fw-runtime`: actor đơn tiến trình (`AppCore`) kèm journal/replay.

Chưa có hạ tầng L1 chuẩn hoá để **giám sát tiến trình con (child process supervisor)** và **điều phối/đồng bộ luồng (flow control & orchestration)** xuyên suốt giữa nhiều system/subsystem khác nhau (ví dụ: `image-browser` <-> `image-viewer` <-> `image-editor`, worker giải mã ảnh/codec cô lập chống crash/OOM, AI/plugin sandbox process, batch export worker).

### Mục tiêu thiết kế đề xuất (RFC trước khi đụng L1)
> Tuân thủ nguyên tắc L1 trong `AGENTS.md`: `0%` GUI / decoder / L2 / L3, không tự khởi tạo ngầm, giữ tính tất định replay.

1. **Process Supervisor & Lifecycle (`fw-shell` mở rộng hoặc đề xuất crate L1 chuyên biệt sau RFC)**:
   - Quản lý vòng đời tiến trình con theo danh tính `(app_id, profile, role, worker_id)`:
     - Spawn có kiểm soát môi trường, working dir, resource limits / RAM cap (khi OS hỗ trợ).
     - **Readiness handshake** (chờ child báo sẵn sàng kèm endpoint/capabilities có timeout rõ ràng).
     - **Heartbeat / Liveness & Restart Policy** (`Never`, `OnFailure` với exponential backoff + circuit breaker).
     - **Graceful Shutdown & Orphan Prevention**: gửi `Shutdown` qua IPC -> `SIGTERM` -> timeout -> `SIGKILL`; gắn cơ chế chống orphan khi parent crash (Linux `PR_SET_PDEATHSIG` / parent-death pipe EOF, Windows Job Object).
2. **Cross-System Synchronization & Flow Control (`fw-protocol` + `fw-ipc` + `fw-runtime`)**:
   - **Typed Task / Job Lease & Cancellation**: phát hành `task_id` / `cancellation_token` xuyên ranh giới tiến trình để huỷ ngay tác vụ cũ khi đổi ảnh/đổi document hoặc đóng app.
   - **Bounded Backpressure (Credit / Queue Limits)**: giới hạn số job in-flight giữa các system (ví dụ Browser gửi batch handoff hoặc Editor gửi tile/plugin job) tránh phình RAM hoặc nghẽn IPC.
   - **State Barrier & Handoff Protocol**: cơ chế chờ đồng bộ trạng thái có deadline (`wait_ready`, `handoff_open`, `sync_ack`) giữa Viewer / Browser / Editor và các child workers.
   - **Observability tích hợp `fw-observe`**: gom health/PID/RSS/queue depth/restart count của các tiến trình con vào chuẩn diagnostics và CLI/MCP.
3. **Lộ trình thực hiện đề xuất**:
   - **Bước A**: Viết RFC thiết kế chi tiết (`docs/plans/l1-process-supervisor-rfc.md`) xác định rõ đặt trong `fw-shell`/`fw-runtime` hay tách crate mới, định nghĩa trait & wire contract trong `fw-protocol`.
   - **Bước B**: Triển khai Supervisor + lifecycle tests (crash recovery, orphan cleanup, graceful shutdown, cancellation, backpressure).
   - **Bước C**: Tích hợp kiểm chứng trên luồng handoff `Browser <-> Viewer <-> Editor` và worker cô lập (ví dụ out-of-process codec/plugin worker).
