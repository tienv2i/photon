# Implementation Plan: Plugin Engine trên Photon Image Viewer (Phase 1)

> **Trạng thái**: **Phase 1 đã triển khai** (A–D) — hợp đồng plugin trong `fw-protocol`, discovery/process
> trong `fw-shell`, UI trong `comp-egui-kit`, tiêu thụ bởi `viewer-{protocol,core,host,headless,cli,gui}`.
> Xem [`viewer-ocr-translate-plugin-plan.md`](viewer-ocr-translate-plugin-plan.md) (Phase 2) và
> `docs/TEST-REPORT.md` §11 để có bằng chứng kiểm chứng.
> **Phạm vi**: hạ tầng Plugin Engine tổng quát + hook `viewer.image_action` trên Viewer.
> **Liên quan**: [`viewer-ocr-translate-plugin-plan.md`](viewer-ocr-translate-plugin-plan.md) — Phase 2
> mở rộng hook `viewer.image_region_action.v1` cho OCR/Translate theo vùng chọn (Sidebar + Overlay).

> **Mục tiêu**: Xây dựng **Plugin Engine tổng quát (không hardcode vào app)** bắt đầu thí điểm trên **`photon-image-viewer`**, tuân thủ chặt ranh giới L1/L2/L3, bảo toàn KPI khởi động (`core_ready < 4 ms`, `0` scan plugin lúc boot, `0%` idle CPU/GPU), 6-crate isolation, và Automation-First (CLI/Headless/MCP/Replay).

---

## 1. Ràng buộc Kiến trúc & KPI Bắt buộc của Image Viewer

Theo `crates/apps/image-viewer/AGENTS.md` và `AGENTS.md`:
1. **Zero Startup Overhead**: Tuyệt đối **không** quét thư mục plugin, **không** đọc `plugin.json`, **không** spawn worker lúc khởi động Viewer. Registry plugin phải khởi tạo **lười (lazy)** khi người dùng mở UI Plugins hoặc gọi `viewerctl plugin ...`.
2. **Repaint-on-Demand**: `0%` CPU/GPU khi idle. Không poll frame liên tục để hỏi tiến độ plugin; tiến trình nền chỉ gọi `repaint_hook` / `ctx.request_repaint()` khi có event tiến độ hoặc hoàn tất.
3. **6-Crate Isolation (`scripts/check_deps.py`)**:
   - `viewer-protocol`, `viewer-core`, `viewer-host`, `viewer-headless`: `0%` GUI (`egui`, `comp-egui-kit`...).
   - `viewer-cli` (`viewerctl`): `0%` GUI, `0%` image decoder, `0%` `fw-runtime`.
4. **Không Biến Tướng Viewer**: Plugin trên Viewer tập trung vào nhóm tác vụ phù hợp Viewer (`viewer.image_action`, `viewer.inspector_section`, `viewer.export`), không biến Viewer thành Editor đa layer hay Manager quản lý thư viện.
5. **Quy tắc Tái sử dụng & Không ảnh hưởng Hiện tại**:
   - Mọi cơ chế mới dùng cơ chế **Additive Capability Negotiation** có phiên bản (`photon.cap.*.v1`).
   - Khi chưa có plugin nào cài đặt, toàn bộ hành vi, startup latency, Peak RSS và `verify_*.py` hiện có phải giữ nguyên `0` hồi quy.

---

## 2. Thiết kế Kỹ thuật Theo Tầng (L1 / L2 / L3)

### 2.1 Tầng L1 (`photon-framework` — `fw-plugin` hoặc module trong `fw-shell` + `fw-protocol`)

> Đề xuất tạo crate L1 nhẹ **`fw-plugin`** (hoặc đặt trong `fw-shell::plugin` + `fw-protocol::plugin` nếu chưa cần tách crate; tách `fw-plugin` giúp cô lập rõ ràng và `viewer-cli` có thể dùng các type manifest thuần từ `fw-protocol` nếu cần). Lưu ý dùng **`serde_json` (`plugin.json`)** đã có sẵn trong workspace để không tăng dependency hay binary size.

1. **Manifest (`plugin.json`)**:
   ```json
   {
     "id": "org.example.smart-upscale",
     "name": "Smart Upscale",
     "version": "0.1.0",
     "api_version": "1.0",
     "entrypoint": "./run-plugin",
     "hooks": ["viewer.image_action"],
     "requires": ["photon.cap.file_path.v1", "photon.cap.progress_cancel.v1"],
     "optional": ["photon.cap.open_output.v1"],
     "params": [
       { "key": "scale", "label": "Scale Factor", "type": "enum", "options": ["2x", "4x"], "default": "2x" },
       { "key": "denoise", "label": "Denoise", "type": "bool", "default": true }
     ]
   }
   ```
   - **Discovery**: Quét theo thứ tự ưu tiên `PHOTON_PLUGIN_DIRS` (nếu set) → `~/.local/share/photon/plugins/<id>/plugin.json` (dev mode thêm `-dev` hoặc đọc chung có ghi rõ).
   - **Validation**: Kiểm tra `api_version` tương thích, `entrypoint` tồn tại & nằm trong thư mục plugin (chống path traversal), `id` hợp lệ.

2. **Capability Negotiation**:
   - `HostCapabilities`: tập hợp `CapabilityId` mà app hỗ trợ (vd Viewer đăng ký: `photon.cap.file_path.v1`, `photon.cap.progress_cancel.v1`, `photon.cap.open_output.v1`, `photon.cap.inspector_kv.v1`).
   - `negotiate(manifest, host_caps)`:
     - Nếu thiếu capability trong `requires` → đánh dấu `PluginAvailability::Incompatible { missing }`, **không** cho chạy nhưng vẫn hiển thị lý do rõ trên UI/CLI.
     - Nếu thiếu capability trong `optional` → plugin vẫn chạy bình thường, host thông báo danh sách `granted_capabilities` trong payload `init`.

3. **Out-of-Process Execution Protocol (NDJSON qua `stdin`/`stdout` hoặc `fw-ipc`)**:
   - **Tại sao chọn NDJSON stdio ở Phase 1**: Đơn giản nhất cho tác giả plugin (Python/Rust/Bash/Go đều đọc/ghi 1 dòng JSON trên `stdin`/`stdout` được), không cần plugin tự bind socket; `fw-shell` quản lý child process, timeout, và orphan cleanup (`PR_SET_PDEATHSIG` trên Linux).
   - **Thông điệp Host → Plugin (`stdin`)**:
     - `{"type": "run", "job_id": "...", "hook": "viewer.image_action", "granted_capabilities": [...], "context": { ... }, "params": { ... }}`
     - `{"type": "cancel", "job_id": "..."}`
   - **Thông điệp Plugin → Host (`stdout`)**:
     - `{"type": "progress", "percent": 45.0, "message": "Upscaling..."}`
     - `{"type": "result", "status": "ok", "outputs": { "open_paths": [...], "inspector_sections": [...] }}`
     - `{"type": "error", "code": "...", "message": "..."}`
   - **An toàn**: Giới hạn kích thước mỗi dòng JSON (vd `<= 1 MiB`), `stderr` thu vào ring buffer phục vụ chẩn đoán (`MAX_STDERR_BYTES`), timeout cấu hình được, bấm Cancel hoặc đổi ảnh/thoát app → gửi `cancel` → grace window (vd `500 ms`) → `kill()`.

---

### 2.2 Tầng L2 (`photon-framework` — `comp-egui-kit`)

Tất cả UI của plugin phải dùng **1 bộ renderer dùng chung**, tuân thủ 9 luật UI trong `AGENTS.md` §4:

1. **Declarative Parameter Form (`comp-egui-kit/src/plugin_ui.rs`)**:
   - Render tự động từ `Vec<PluginParamSpec>` + `serde_json::Map<String, Value>`:
     - `bool` → `setting_toggle_row`
     - `int` / `float` → `labeled_scrubber` / slider
     - `enum` (2–3 mục) → `segmented_control`; (`>= 4` mục) → `ComboBox`
     - `color` → `preset_color_dropdown`
     - `text` / `path` → `setting_row` + `TextEdit` (và nút Browse nếu `path`)
2. **Plugin Catalog & Runner Modal**:
   - Dùng `modal_dialog_with_footer` (`Order::Middle` backdrop + `Order::Foreground` dialog) + `DialogFooterSpec` (`Restore Default` trái `---` `Run` | `Close` phải).
   - Hiển thị danh sách plugin khả dụng cho hook hiện tại, badge trạng thái tương thích capability, thanh tiến độ + nút `Cancel` khi job đang chạy.

---

### 2.3 Tầng L3 (`crates/apps/image-viewer/*`)

1. **`viewer-protocol` (`crates/apps/image-viewer/protocol/src/lib.rs`)**:
   - Bổ sung `ViewerCommand`:
     - `ListPlugins { #[serde(default)] refresh: bool }`
     - `RunPlugin { plugin_id: String, #[serde(default)] params: serde_json::Value }`
     - `CancelPluginJob { job_id: String }`
   - Bổ sung `ViewerPluginSummary`, `ViewerPluginJobState` vào snapshot/response để CLI, Headless, MCP và GUI đọc cùng một nguồn sự thật.
   - (Tuỳ chọn) Thêm `ViewerQuickActionId::Plugins` để người dùng có thể ghim lên toolbar hoặc mở từ menu/command palette.

2. **`viewer-core` (`crates/apps/image-viewer/core/src/lib.rs`)**:
   - Giữ `plugin_registry: Option<PluginRegistry>` (mặc định `None` lúc khởi động = `0 ms` overhead).
   - **Viewer Host Capability Adapter**:
     - Xây dựng `ViewerPluginContext` từ ảnh đang xem:
       - Nếu là file thường trên đĩa → cung cấp `file_path` (`photon.cap.file_path.v1`).
       - Nếu đang xem trang trong container `.cbz`/`.zip`/`.pdf` (`VirtualEntryRef`) → **không** gán `file_path` giả; nếu plugin chỉ nhận `file_path`, chặn sạch sẽ với thông báo `"Plugin requires a regular file on disk (not archive/PDF entry)"` (trừ khi về sau bổ sung `photon.cap.extracted_entry.v1`).
     - Xử lý kết quả trả về từ plugin **đi qua `AppCore` command**:
       - `open_paths` → gọi luồng `OpenFiles` / `Open` chuẩn của `viewer-core` (tôn trọng `VolumeIoGate` và cache).
       - `inspector_sections` → lưu vào state hiển thị trong panel Info/Inspector của Viewer (tự xóa khi chuyển ảnh).
   - **Lifecycle**: Khi nhận `Next`, `Previous`, `Open`, hoặc `Shutdown`, tự động hủy job plugin đang chạy (nếu job gắn với ảnh cũ).

3. **`viewer-cli` (`crates/apps/image-viewer/cli/src/main.rs`)**:
   - Thêm subcommand:
     - `viewerctl plugin list [--refresh]`
     - `viewerctl plugin run <plugin_id> [--param key=value ...]`
     - `viewerctl plugin cancel <job_id>`
   - Đảm bảo `viewer-cli` chỉ gửi `ViewerCommand` qua `fw-ipc`, không kéo bất kỳ crate GUI/decoder/runtime nào.

4. **`viewer-gui` (`crates/apps/image-viewer/gui/src/*`)**:
   - Thêm nút/menu mở `Plugins…` (khi chưa click thì không chạm tới `PluginRegistry`).
   - Nối `comp_egui_kit::plugin_ui` để render form tham số & tiến độ của plugin được chọn.
   - Dùng `repaint_hook` khi `viewer-core` cập nhật `ViewerPluginJobState` để giữ `0%` idle CPU/GPU.

---

## 3. Lộ trình Thực hiện Từng Bước

### Giai đoạn A: L1 + L2 (`photon-framework`)
1. Tạo `fw-plugin` (manifest `plugin.json`, `PluginParamSpec`, `CapabilityId`, `negotiate`, `PluginProcessRunner` với NDJSON stdio + cancel + timeout + stderr ring buffer).
2. Thêm `comp-egui-kit::plugin_ui` (declarative form renderer + catalog/runner modal).
3. Viết unit test đầy đủ ở `photon-framework` (manifest validation, capability mismatch, mock script progress + cancel + crash recovery).
4. Commit & push `photon-framework`.

### Giai đoạn B: L3 (`photon` — `image-viewer`)
1. Cập nhật `Cargo.lock` trong `photon` trỏ tới `photon-framework` mới.
2. Nối `viewer-protocol` → `viewer-core` (lazy registry + capability adapter) → `viewer-cli` → `viewer-gui`.
3. Tạo **1 plugin mẫu không biên dịch chung với app** tại `scripts/fixtures/plugins/sample-image-info/` (ví dụ script Python/sh đọc `stdin` JSON, báo progress 2 bước, trả về `inspector_sections` + optional `open_paths`) để kiểm chứng cơ chế zero-hardcode.

---

## 4. Kế hoạch Kiểm chứng (Verification Plan)

1. **Dependency & Build Gate**:
   - `just check` (`check_deps.py` phải pass 100%: `viewer-{protocol,core,host,headless,cli}` không kéo GUI/L2).
   - `just build viewer --with-headless`.
2. **Zero-Regression & Startup Benchmark**:
   - Chạy `python3 scripts/verify_e2e_and_bench.py`: xác nhận Startup Latency, Peak RSS, Replay 0 divergences không bị ảnh hưởng khi không dùng plugin.
   - Chạy `python3 scripts/verify_phase6_ux_reader_modes.py` và `python3 scripts/verify_phase8_containers_and_streaming.py`.
3. **Plugin E2E Verification (`scripts/verify_viewer_plugins.py` [NEW])**:
   - Chạy `viewer-headless` / `viewer-gui` với `PHOTON_PLUGIN_DIRS=scripts/fixtures/plugins`:
     - `viewerctl plugin list` liệt kê đúng plugin mẫu (không hardcode trong Rust).
     - `viewerctl plugin run ...` trên file ảnh thật → nhận `inspector_sections` / kết quả thành công.
     - Test hủy job giữa chừng (`cancel`) & test crash plugin (plugin exit code != 0) → Viewer **không crash**, báo lỗi sạch.
     - Test mở file `.cbz`/`.pdf` → plugin yêu cầu `file_path.v1` bị từ chối an toàn với thông báo rõ ràng.

---

## 5. Mở rộng Phase 2 — Region OCR/Translate

Phase 1 ở trên giữ nguyên (hook `viewer.image_action`, plugin nhận `file_path`).
Phase 2 không sửa hook đó mà **bổ sung additive**:

- Hook mới: `viewer.image_region_action.v1` với `operation: ocr | translate | ocr_translate`.
- Capability mới: `region_snapshot.v1`, `region_geometry.v1`, `ocr_blocks.v1`,
  `translation.v1`, `language_metadata.v1` (cộng `progress_cancel.v1` đã có).
- Vị trí triển khai: contract trong `fw-protocol::plugin`, discovery/process runner trong
  `fw-shell::plugin` (không tạo crate mới ở giai đoạn này).
- Plugin **không** nhận source path trực tiếp: Viewer decode oriented RGBA → crop → PNG tạm →
  descriptor gửi qua NDJSON. Đây là cách xử lý triệt để các lỗi JP2/HEIC/AVIF và entry trong
  `.cbz`/`.zip`/`.pdf`.
- UI: Sidebar `Tools / Tool Options / Results` + overlay box trên canvas, tool mặc định tắt.
- Reader mode: Single, Dual (LTR/RTL), Vertical (Webtoon) qua `ReaderLayoutMapper`.

Chi tiết thiết kế, hợp đồng dữ liệu, băm task A–O, đánh giá ảnh hưởng và kiểm chứng nằm trong
[`viewer-ocr-translate-plugin-plan.md`](viewer-ocr-translate-plugin-plan.md).
