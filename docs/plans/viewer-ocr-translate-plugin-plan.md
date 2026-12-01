# Plan — Viewer OCR & Translate Region Plugin

> **Trạng thái**: **Đã triển khai A–J + O** (O4 bump để lại cho bước phát hành). **K/L/M(phần còn lại)/N còn tiếp** — hợp nhất vào backlog `T6` của [`technical-debt-and-remaining-work.md`](technical-debt-and-remaining-work.md). UI/state cleanup hiện thời theo [`architecture-settings-and-ux-polish-plan.md`](architecture-settings-and-ux-polish-plan.md) Yêu cầu 5.
>
> **Bằng chứng hiện có**: `just check` (dep/clippy/test) PASS, `scripts/verify_viewer_ocr_translate.py` PASS, `verify_phase5_glow_tiled_lod.py` PASS, `docs/TEST-REPORT.md` §11.
> **Phạm vi**: `crates/framework/{fw-protocol,fw-shell}`, `crates/components/comp-egui-kit`, và `crates/apps/image-viewer/*` (monorepo in-repo).
> **Liên quan**:
> - [`../archive/plans/viewer-plugin-engine-plan.md`](../archive/plans/viewer-plugin-engine-plan.md) — Phase 1 Plugin Engine tổng quát (đã xong, lưu trữ).
> - [`viewer-toolbar-hud.md`](viewer-toolbar-hud.md) — HUD toolbar, **không phụ thuộc** plan này.
> - [`technical-debt-and-remaining-work.md`](technical-debt-and-remaining-work.md) — backlog tổng hợp (`T6`, `T9`, `T17`).

---

## 1. Mục tiêu

Xây dựng workflow **OCR & Translate theo vùng chọn** trên Photon Viewer, dưới dạng plugin
không hardcode vào app:

1. Người dùng bật tool `OCR`, `Translate` hoặc `OCR + Translate`.
2. Kéo một vùng trên canvas.
3. Viewer crop đúng vùng ảnh, gửi cho plugin OCR/Translate.
4. Sidebar hiển thị **Tools / Tool Options / Results**, có progress và trạng thái job.
5. Overlay trên canvas vẽ box vùng chọn, box OCR và box bản dịch.
6. Hỗ trợ đủ **Single**, **Dual** và **Vertical (Manhwa/Webtoon)**.
7. Không khởi tạo plugin, process hay AI model khi mở ứng dụng; chỉ khởi tạo lười ở lần dùng đầu.
8. Ảnh JP2/HEIC/AVIF, entry trong `.cbz`/`.zip`/`.pdf`, ảnh có EXIF orientation đều OCR được
   thông qua snapshot do Viewer tạo, **không** đưa source path thô cho plugin.

### Ngoài phạm vi

- Inpaint / xoá text gốc / thay chữ vào pixel ảnh (thuộc Editor).
- Batch OCR toàn thư mục (thuộc Manager).
- Dịch file phụ đề, PDF text layer, hoặc export tài liệu.
- Shared-memory snapshot (để sau; MVP dùng file PNG tạm).

---

## 2. Ràng buộc bắt buộc

### 2.1 Kiến trúc

- `viewer-{protocol,core,host,headless}`: `0%` GUI.
- `viewer-cli` (`viewerctl`): `0%` GUI, `0%` image decoder, `0%` `fw-runtime`.
- Mọi widget dùng chung nằm ở L2 (`comp-egui-kit`, `comp-egui-viewport`, `comp-image`,
  `comp-open`, `comp-dir-scan`), không nhân bản vào L3.
- `fw-protocol::plugin` và `fw-shell::plugin` chỉ được `viewer-core`/`viewer-host` dùng; Manager và Editor không phụ thuộc.

### 2.2 KPI của Viewer

- Không quét thư mục plugin lúc boot.
- Không đọc `plugin.json` lúc boot.
- Không spawn process/worker/model lúc boot.
- Không poll tiến độ mỗi frame; chỉ repaint khi có event.
- Idle giữ `0%` CPU/GPU.
- `core_ready`, `content_ready`, `gui_frame_ready`, Peak RSS không đổi khi không dùng plugin.

### 2.3 UI

- Viewer dùng **Card / Dashboard**: panel sidebar là card độc lập, gutter `>= 8pt`,
  wrapper trong suốt trên `bg_app`.
- Tool Options theo mô hình Editor nhưng dùng primitive L2 và spacing của Viewer.
- Không thêm nút toolbar mặc định trong MVP; mở từ menu `View` và Quick Actions catalog.
- Staged draft cho Tool Options nếu có nhiều tham số; thay đổi nhỏ (toggle overlay) áp dụng ngay.

### 2.4 Automation-First

- CLI, Headless, MCP và Journal/Replay phải đi qua cùng command/state như GUI.
- Không có nhánh logic chỉ tồn tại trong GUI.

---

## 3. Quyết định đã chốt

| Quyết định | Lựa chọn | Lý do |
|---|---|---|
| Truyền crop cho plugin | **File PNG tạm + descriptor** trong NDJSON | Cross-platform, plugin đa ngôn ngữ, không nhồi base64 vào JSON; giữ interface để nâng cấp shared memory |
| Live translation | **OCR live mặc định; Translate live khi model local đã warm**, cold/remote thì dịch khi thả chuột | Đáp ứng live translate mà không cold-start model hoặc gọi network mỗi lần kéo |
| Tổ chức plugin | **Một plugin combined cho MVP**, pipeline trong tách `OCR → Translate` | Giảm một vòng IPC và một lần crop; vẫn cho phép thay riêng từng stage |
| Overlay kết quả | **Box riêng, không ghi đè text gốc, không sửa ảnh** | Đúng ranh giới Viewer; không rơi vào Editor/inpaint |

### 3.1 Hệ quả

- Snapshot là **nguồn sự thật duy nhất** cho plugin; plugin không nhận `file_path` trực tiếp.
- Job có `generation` và `content_generation`; kết quả cũ bị discard.
- Một plugin combined mặc định, nhưng capability negotiation cho phép OCR-only/Translate-only.
- `Replace source text` để phase sau và chỉ thuộc Editor.

---

## 4. Kiến trúc

```text
Viewer Canvas
    │
    ├── Region Interaction (tool state machine)
    │       ├── Single page
    │       ├── Dual page (LTR/RTL)
    │       └── Vertical strip (Webtoon)
    │
    ├── ReaderLayoutMapper
    │       └── canvas ↔ source/page/tile coordinates
    │
    ├── RegionSnapshotProvider
    │       ├── viewport snapshot (preview)
    │       └── source snapshot (full quality)
    │
    ├── RegionJobCoordinator
    │       ├── debounce + generation
    │       ├── cancel/supersede
    │       └── progress channel
    │
    ├── Lazy Plugin Session
    │       ├── fw-shell::plugin process
    │       ├── OCR stage (lazy init)
    │       └── Translate stage (lazy init)
    │
    ├── Overlay Layer
    │       ├── selection
    │       ├── OCR boxes
    │       ├── translation boxes
    │       └── progress/error
    │
    └── OCR & Translate Sidebar
            ├── Tools
            ├── Tool Options
            └── Results
```

### 4.1 Module dự kiến

| Tầng | Module / file | Trách nhiệm |
|---|---|---|
| L1 | `crates/framework/{fw-protocol,fw-shell}` | manifest/contract trong `fw-protocol::plugin`, discovery/process runner trong `fw-shell::plugin` |
| L2 | `comp-egui-kit::plugin_ui` | form tham số, catalog row, progress row, result card |
| L3 protocol | `viewer-protocol/src/{lib,config}.rs` | command/state/config region OCR |
| L3 core | `viewer-core/src/region_*.rs` | snapshot store, job coordinator, capability adapter |
| L3 gui | `viewer-gui/src/components/region_*.rs` | selection, overlay, sidebar |
| L3 cli | `viewer-cli/src/main.rs` | `viewerctl plugin/region-ocr` |
| L3 headless | `viewer-headless/src/*` | handler không GUI |

---

## 5. Hợp đồng dữ liệu

### 5.1 Capability

```text
photon.cap.region_snapshot.v1
photon.cap.region_geometry.v1
photon.cap.progress_cancel.v1
photon.cap.ocr_blocks.v1
photon.cap.translation.v1
photon.cap.language_metadata.v1
```

### 5.2 Hook và operation

```text
viewer.image_region_action.v1
    operation: ocr | translate | ocr_translate
```

### 5.3 Snapshot descriptor

```json
{
  "path": "/tmp/photon-region-<job>/region.png",
  "format": "png",
  "width": 1280,
  "height": 720,
  "checksum": "sha256:...",
  "source": {
    "document_id": "file:/path/to/page.cbz#3",
    "page_index": 3,
    "orientation_applied": true
  }
}
```

- Ghi atomic: temp file → rename.
- Mỗi job một thư mục tạm.
- Xoá sau khi result được consume; giữ tối đa vài snapshot gần nhất cho Retry.
- Giới hạn pixel/byte; vùng quá lớn bị chia segment hoặc từ chối.

### 5.4 Geometry

```json
{
  "source": { "x": 0.12, "y": 0.20, "width": 0.48, "height": 0.22 },
  "display": {
    "canvas_x": 420.0,
    "canvas_y": 180.0,
    "canvas_width": 720.0,
    "canvas_height": 220.0
  },
  "reader_mode": "single",
  "page_rects": []
}
```

- Toạ độ source chuẩn hoá `0..1` hoặc pixel source; toạ độ display chỉ dùng overlay.
- Dual/Webtoon trả nhiều `page_rects`/segment.

### 5.5 Kết quả

```rust
struct OcrBlock {
    rect: SourceRect,
    text: String,
    confidence: f32,
    language: Option<String>,
}

struct TranslationSegment {
    block_index: usize,
    source_text: String,
    translated_text: String,
    source_language: String,
    target_language: String,
}
```

### 5.6 Manifest plugin

```json
{
  "id": "org.photon.ocr-translate",
  "name": "OCR & Translate",
  "version": "0.1.0",
  "api_version": "1.0",
  "entrypoint": "./run-plugin",
  "hooks": ["viewer.image_region_action.v1"],
  "operations": ["ocr", "translate", "ocr_translate"],
  "requires": [
    "photon.cap.region_snapshot.v1",
    "photon.cap.region_geometry.v1",
    "photon.cap.progress_cancel.v1"
  ],
  "optional": ["photon.cap.language_metadata.v1"],
  "runtime": {
    "lazy_init": true,
    "keep_warm": true,
    "idle_shutdown_ms": 300000
  },
  "model_runtime": "local",
  "network_required": false,
  "memory_hint_mib": 1200
}
```

---

## 6. Input model trên canvas

### 6.1 Trạng thái

```rust
enum RegionToolState {
    Inactive,
    Armed { operation: RegionOperation },
    Dragging { operation: RegionOperation, start: Pos2, current: Pos2 },
    Pending { region_id: RegionId, job_id: JobId },
    ShowingResult { region_id: RegionId, job_id: JobId },
    Error { region_id: RegionId, message: String },
}
```

### 6.2 Ưu tiên input

```text
modal dialog
  > middle-button drag (pan)
  > Space + left-button drag (pan)
  > active region tool drag
  > canvas zoom / navigation hiện tại
```

Hiện tại canvas dùng `resp.dragged()` cho pan; khi tool **Inactive**, hành vi này phải giữ nguyên
100%. Khi tool **Armed/Dragging**, left-drag chuyển thành chọn vùng; pan chuyển sang
middle-click hoặc `Space` + left-drag.

### 6.3 Phím

| Input | Hành vi |
|---|---|
| `Escape` | Huỷ drag → cancel job → đóng overlay, theo thứ tự trạng thái |
| `Space` (giữ) | Tạm chuyển sang pan, không tạo vùng mới |
| Middle-drag | Pan, không làm mất tool đang bật |
| Left-drag | Chọn vùng khi tool active |
| Click overlay box | Focus result item tương ứng trong sidebar |

### 6.4 Ngưỡng

- Vùng nhỏ hơn `24 × 24` px: bỏ qua.
- Preview chỉ submit khi vùng đổi `> 8 px`.
- Debounce `180 ms`.
- Chỉ một preview job và một full job active.

---

## 7. Single / Dual / Vertical

### 7.1 Interface

```rust
trait ReaderLayoutMapper {
    fn hit_test(&self, canvas_pos: Pos2) -> Option<PageHit>;
    fn canvas_rect_to_source_regions(&self, rect: Rect) -> Vec<SourceRegion>;
    fn source_to_canvas_rect(&self, region: &SourceRegion) -> Rect;
}
```

### 7.2 Single

- Một page, map trực tiếp canvas → source.
- Clamp vùng vào page bounds.

### 7.3 Dual

- Xác định vùng thuộc trang trái, phải, gutter hay cả hai.
- Cắt qua gutter → tách thành hai `SourceRegion`.
- OCR từng page, merge theo thứ tự đọc:
  - LTR: trái → phải.
  - RTL: phải → trái.
- Overlay giữ một khung ngoài, box con theo từng page.

### 7.4 Vertical (Manhwa/Webtoon)

- Map theo chiều dọc, vùng có thể cắt nhiều segment/tile.
- Dùng tiled source snapshot, không chụp framebuffer.
- Giới hạn chiều cao/pixel; vùng quá lớn chia segment.
- Overlay neo theo toạ độ từng segment để cuộn vẫn đúng.

---

## 8. Snapshot pipeline & định dạng khó

```text
Viewer open/decode
    ↓
oriented RGBA source (comp-open / comp-image / VirtualEntryRef)
    ↓
RegionSnapshotProvider
    ↓
normalized PNG crop
    ↓
OCR / Translate plugin
```

### 8.1 Hai loại snapshot

| Loại | Khi dùng | Đặc điểm |
|---|---|---|
| `ViewportSnapshot` | Trong lúc kéo, preview | Nhanh, phụ thuộc zoom |
| `SourceSnapshot` | Thả chuột / Run / Retry | Chính xác, decode từ source |

### 8.2 Định dạng

- **JP2**: decode qua pipeline `comp-open`/`comp-image`; không để plugin tự đọc.
- **HEIC/HEIF/AVIF**: giữ lazy `dlopen` codec; chỉ load khi snapshot cần.
- **`.cbz`/`.zip`/`.pdf`**: dùng `VirtualEntryRef`; không cấp `file_path` giả.
- **EXIF orientation**: áp dụng trước khi crop; geometry trả `orientation_applied: true`.
- **Lỗi decode**: trả error code rõ (`decode_unsupported`, `decode_failed`) và message trong sidebar.

---

## 9. Lazy AI lifecycle

```text
Viewer startup
    ├── plugin_registry = None
    ├── không scan plugin dir
    └── không spawn process/model

Mở sidebar OCR
    └── discover() lần đầu (chỉ đọc manifest)

Bật tool
    └── start process nếu cần

Vùng đầu tiên
    ├── init OCR model (progress riêng)
    └── init Translate model khi cần (progress riêng)

Idle shutdown
    └── đóng process/model theo idle_shutdown_ms
```

### 9.1 Trạng thái hiển thị

```text
Plugin chưa khởi tạo
Đang khởi tạo plugin
Đang tải OCR model
Đang tải Translate model
Sẵn sàng
Đang nhận dạng
Đang dịch
Hoàn tất / Đã huỷ / Lỗi
```

### 9.2 Cancel & crash

- Đổi ảnh, đổi page, đổi reader mode, đóng sidebar, tắt tool → `cancel` + grace + `kill`.
- Plugin crash → error result, Viewer không crash.
- Cancel trong lúc init model không treo UI.
- Process orphan được dọn bằng `PR_SET_PDEATHSIG` (Linux) và grace window.

---

## 10. UI

### 10.1 Sidebar

Ba panel card độc lập:

1. **Tools**: `[OCR] [Translate] [OCR + Translate]`.
2. **Tool Options**: source/target language, engine, live preview, overlay toggles.
3. **Results**: mỗi item có status, text, confidence, `Show/Retry/Copy/Clear`.

Semantic id dự kiến:

```text
panel-ocr-tools
btn-ocr-tool-ocr
btn-ocr-tool-translate
btn-ocr-tool-both
panel-ocr-options
panel-ocr-results
ocr-result-<n>
ocr-overlay-<n>
```

### 10.2 Overlay

Thứ tự layer:

```text
canvas image
  → selection
  → OCR boxes
  → translation boxes
  → progress badge
  → interaction handles
```

- Không bake overlay vào texture ảnh.
- Không vẽ gì khi chưa có result.
- Click box → focus result item.
- Toggle `Show OCR`, `Show Translation`, `Fit text to box`.
- `Replace source text` **không** thuộc MVP.

### 10.3 Tool Options

- Thay đổi nhỏ (toggle overlay, live preview) áp dụng ngay.
- Thay đổi ngôn ngữ/engine dùng staged draft + `Apply`, tránh submit job mỗi lần gõ.
- Đổi ngôn ngữ làm cancel preview cũ.

---

## 11. Băm nhỏ công việc

Ký hiệu: `[F]` framework, `[V]` viewer; `S` ≈ nửa ngày, `M` ≈ 1 ngày.

### Phase A — Contract & capability `[F]`

| ID | Việc | File chính | Size |
|---|---|---|---|
| A1 | Thêm `CapabilityId` cho region snapshot/geometry/OCR/translation | `fw-protocol::plugin` | S |
| A2 | Thêm `PluginHook::ImageRegionAction` + `RegionOperation` | `fw-protocol::plugin` | S |
| A3 | `RegionSnapshotDescriptor` | `fw-protocol::plugin` | S |
| A4 | `RegionGeometry` + `reader_mode` | `fw-protocol::plugin` | S |
| A5 | `OcrBlock`, `TranslationSegment`, `JobProgress`, `PluginResult` | `fw-protocol::plugin` | S |
| A6 | NDJSON schema v1 có `schema_version` | `fw-protocol::plugin` | S |
| A7 | Manifest mở rộng `operations`, `runtime`, `model_runtime` | `fw-protocol::plugin` | S |
| A8 | Serde round-trip + unknown-field tests | `fw-protocol::plugin` | S |
| A9 | Fixture plugin Python tối thiểu | `scripts/fixtures/plugins/ocr-translate` | S |

**Gate A**: `cargo test -p fw-protocol` pass; fixture chạy tay được.

### Phase B — Discovery & negotiation `[F]`

| ID | Việc | Size |
|---|---|---|
| B1 | Resolve `PHOTON_PLUGIN_DIRS` → user dir → dev dir | S |
| B2 | `discover_manifests()` bỏ entry lỗi, không panic | S |
| B3 | Validate `id`, `api_version`, `entrypoint` containment | S |
| B4 | `negotiate()` requires/optional/granted | S |
| B5 | `PluginRegistry` lazy `Option` | S |
| B6 | Test malformed/duplicate/priority/incompatible | M |
| B7 | Commit framework + sync `Cargo.lock` | S |

**Gate B**: không filesystem scan trước `discover()`.

### Phase C — Process runner `[F]`

| ID | Việc | Size |
|---|---|---|
| C1 | Spawn child + NDJSON stdin/stdout | M |
| C2 | Giới hạn line, parse error chuẩn hoá | S |
| C3 | Forward progress qua channel | S |
| C4 | Cancel + grace + kill + `PDEATHSIG` | M |
| C5 | Timeout job và timeout init | S |
| C6 | `job_generation` discard result trễ | S |
| C7 | Test progress/cancel/crash/hang/output rác | M |

**Gate C**: fixture chạy đủ, không leak process.

### Phase D — L2 UI primitives `[F]`

| ID | Việc | Size |
|---|---|---|
| D1 | Renderer param language/enum/bool/scrubber | M |
| D2 | `plugin_catalog_row` | S |
| D3 | `plugin_job_progress_row` + Cancel | S |
| D4 | `plugin_result_card` | S |
| D5 | Semantic id ổn định | S |
| D6 | Widget test trạng thái disabled/incompatible/progress | S |

**Gate D**: không widget plugin logic trong `viewer-gui`.

### Phase E — Viewer protocol & config `[V]` — **DONE**

| ID | Việc | File chính | Size |
|---|---|---|---|
| E1 | Commands region plugin/job/tool/preview | `viewer-protocol/src/lib.rs` | S |
| E2 | State `RegionToolState`/`RegionJobState`/`RegionResultSummary`/`OverlayBox` | `viewer-protocol/src/lib.rs` | M |
| E3 | Config OCR languages/engine/live/overlay | `viewer-protocol/src/config.rs` | M |
| E4 | `sanitized()` clamp | `viewer-protocol/src/config.rs` | S |
| E5 | `ui_prefs` from/sync/draft/commit | `viewer-gui/src/ui_prefs.rs` | M |
| E6 | Test command names + config cũ vẫn load | protocol tests | S |

**Gate E**: `check_deps.py` pass; protocol không kéo GUI.

### Phase F — Core lazy pipeline `[V]` — **DONE**

| ID | Việc | File chính | Size |
|---|---|---|---|
| F1 | `plugin_registry = None` lúc boot | `viewer-core/src/lib.rs` | S |
| F2 | `ListRegionPlugins` discover lần đầu | `viewer-core` | S |
| F3 | Capability adapter, không cấp path cho virtual entry | `viewer-core` | M |
| F4 | Snapshot store atomic + checksum + LRU | `viewer-core/src/region_snapshot.rs` | M |
| F5 | Cleanup khi Next/Previous/Open/Shutdown | `viewer-core` | S |
| F6 | Job coordinator generation/cancel/progress | `viewer-core/src/region_jobs.rs` | M |
| F7 | Sanitize result | `viewer-core` | S |
| F8 | Test fake runner: stale/cancel/crash/virtual entry | core tests | M |

**Gate F**: `core_ready` không đổi.

### Phase G — CLI / Headless / MCP `[V]` — **DONE**

| ID | Việc | Size |
|---|---|---|
| G1 | `viewerctl plugin list [--refresh]` | S |
| G2 | `viewerctl region-ocr run` | M |
| G3 | `viewerctl region-ocr cancel` | S |
| G4 | Headless handler dùng chung core | M |
| G5 | MCP tools region plugin | M |
| G6 | Journal params + checksum, không pixel | S |
| G7 | Test isolation `viewer-cli` | S |

**Gate G**: headless OCR fixture chạy không cần OpenGL.

### Phase H — Canvas selection Single `[V]` — **DONE (logic + `[manual]` cho drag thật)**

| ID | Việc | File chính | Size |
|---|---|---|---|
| H1 | State machine region tool | `viewer-gui/src/components/region_tool.rs` | M |
| H2 | Pointer priority + Space/middle pan | `canvas_stage.rs` | M |
| H3 | Single mapper canvas→source | `region_mapper.rs` | M |
| H4 | Min/max region guard | `region_tool.rs` | S |
| H5 | Selection rect + handles + badge | `region_overlay.rs` | S |
| H6 | Escape theo trạng thái | `region_tool.rs` | S |
| H7 | Unit test round-trip/DPI/priority | `region_*` tests | M |

**Gate H**: tool tắt → pan/zoom cũ không đổi.

### Phase I — OCR MVP `[V]` — **DONE**

| ID | Việc | Size |
|---|---|---|
| I1 | Mouse-up → source snapshot → start OCR | M |
| I2 | Progress channel → sidebar + badge | S |
| I3 | OCR boxes overlay + click focus | M |
| I4 | Sidebar result item | S |
| I5 | Stale result discard | S |
| I6 | Fixture fake OCR theo vùng | S |
| I7 | Screenshot Dark/Light + DPI `1.25×` | S |

**Gate I**: OCR chạy hết pipeline với fixture.

### Phase J — Translate `[V]` — **DONE**

| ID | Việc | Size |
|---|---|---|
| J1 | Chain OCR → Translate, tái dùng snapshot | M |
| J2 | Tool Options languages/engine/live | M |
| J3 | Translation overlay box | M |
| J4 | Toggle OCR/Translation/Fit | S |
| J5 | Retry/Copy/Clear | S |
| J6 | Test đổi ngôn ngữ → cancel job cũ | S |

**Gate J**: Translate lỗi không làm mất OCR result.

### Phase K — Live preview `[V]` — **CHƯA (constants `PREVIEW_DEBOUNCE_MS`/`PREVIEW_MOVE_EPSILON_PT` đã có)**

| ID | Việc | Size |
|---|---|---|
| K1 | Debounce `180 ms` | S |
| K2 | Ngưỡng đổi vùng `8 px` | S |
| K3 | Supersede preview job | M |
| K4 | Policy `Auto`: translate live khi model warm | M |
| K5 | Badge preview/full | S |
| K6 | Đo idle `0%` repaint | S |

**Gate K**: tối đa một job active; idle không repaint.

### Phase L — Dual & Vertical `[V]` — **CHƯA**

| ID | Việc | Size |
|---|---|---|
| L1 | `PageHit` + gutter split | M |
| L2 | Dual LTR/RTL merge order | S |
| L3 | Multi-source crop + merge OCR | M |
| L4 | Overlay map ngược từng page | M |
| L5 | Vertical segment mapping | M |
| L6 | Tiled snapshot cho vùng nhiều tile | M |
| L7 | Oversized guard + chunking | M |
| L8 | E2E Dual RTL/LTR + Vertical | M |

**Gate L**: cùng tool hoạt động ở 3 reader mode.

### Phase M — Định dạng khó `[V]` — **MỘT PHẦN** (virtual `.cbz/.zip/.pdf` snapshot + `virtual_entry` đã kiểm chứng; JP2/HEIC `[manual]`)**

| ID | Việc | Size |
|---|---|---|
| M1 | JP2 snapshot smoke | S |
| M2 | HEIC snapshot + lazy codec | M |
| M3 | EXIF orientation snapshot | S |
| M4 | `.cbz`/`.zip`/`.pdf` virtual entry snapshot | M |
| M5 | Error message khi decode unavailable | S |
| M6 | Regression phase 4/8 | S |

**Gate M**: plugin không nhận path JP2/HEIC thô.

### Phase N — Model lifecycle `[F/V]` — **CHƯA**

| ID | Việc | Size |
|---|---|---|
| N1 | State init OCR/Translate/ready | S |
| N2 | Init từng stage riêng | M |
| N3 | Idle shutdown | S |
| N4 | Cancel trong lúc init | S |
| N5 | Crash isolation | S |
| N6 | Giới hạn 1 full + 1 preview | S |

**Gate N**: cold start không block UI thread.

### Phase O — Verification & docs `[V]` — **DONE (O1/O3/O5/O6; O4 bump để lại cho bước phát hành)**

| ID | Việc | Size |
|---|---|---|
| O1 | `scripts/verify_viewer_ocr_translate.py` | M |
| O2 | 18 kịch bản E2E | M |
| O3 | Cập nhật `CLI/STATE/TEST-REPORT/HANDOFF/README` | M |
| O4 | Bump version `0.x.y-dev` | S |
| O5 | `just check` + build + toàn bộ verify | M |
| O6 | Ghi `[auto]`/`[manual]` | S |

---

## 12. Ảnh hưởng tới app đang dùng

| Phase | Ảnh hưởng | Ghi chú |
|---|---|---|
| A–D | **Không** | Chưa được gọi từ Viewer; Manager/Editor không phụ thuộc |
| E | **Không về hành vi** | Config key mới có default; journal replay giữ default |
| F | **Không** | Registry `None`, không scan/spawn |
| G | **Không với GUI** | Chỉ thêm CLI/MCP command |
| H | **Chỉ khi bật tool** | Menu mới; tool tắt → left-drag pan như cũ |
| I–J | **Chỉ khi dùng** | Sidebar/overlay ẩn khi chưa dùng |
| K | **Chỉ khi kéo** | Timer chỉ chạy khi job active |
| L | **Chỉ khi dùng ở Dual/Vertical** | Không đổi navigation hiện tại |
| M | **Không khi xem bình thường** | Chỉ snapshot path |
| N | **Sau khi dùng** | RAM model có thể tăng; idle shutdown |
| O | **Có** | Version hiển thị đổi |

### 12.1 Mốc phát hành

1. **Mốc 1 (A–G)**: hạ tầng vô hình, zero UX change.
2. **Mốc 2 (H–J)**: tool opt-in, không bật thì như cũ.
3. **Mốc 3 (K–N)**: live preview + 3 mode + lifecycle.
4. **Mốc 4 (O)**: docs/version.

### 12.2 Điều kiện zero-impact

- Không thêm nút toolbar mặc định.
- `plugin_registry = None` lúc boot.
- Không polling; chỉ repaint theo event.
- Tool tắt: input cũ giữ nguyên.
- Config mới có `#[serde(default)]`.
- Protocol additive; replay không lệch.
- `fw-protocol::plugin` + `fw-shell::plugin` chỉ Viewer dùng.

---

## 13. Kiểm chứng

### 13.1 Unit

- Canvas ↔ source cho Single/Dual/Webtoon.
- Clamp, min/max region, DPI.
- Pointer priority, Space/middle pan.
- Stale generation, cancel, crash.
- JP2/HEIC snapshot normalization.
- Overlay coordinate round-trip.

### 13.2 Integration

- Boot không scan/spawn.
- Mở sidebar mới discover.
- Tool đầu tiên mới start process.
- Plugin crash không làm Viewer crash.
- Cancel khi đổi ảnh/đóng sidebar.
- Virtual entry vẫn OCR được.
- Result sidebar và overlay cùng `region_id`.

### 13.3 E2E

Script mới `scripts/verify_viewer_ocr_translate.py`:

1. Startup không có plugin/model process.
2. Mở sidebar.
3. Bật OCR tool.
4. Kéo vùng.
5. Có progress.
6. Có OCR overlay.
7. Có result sidebar.
8. Bật Translate.
9. Có translated overlay.
10. Cancel giữa chừng.
11. Đổi ảnh khi job đang chạy.
12. Single.
13. Dual LTR.
14. Dual RTL.
15. Vertical.
16. JP2.
17. HEIC.
18. CBZ/PDF virtual entry.
19. Dark/Light screenshot.
20. DPI `1.25×` rect.

### 13.4 Lệnh

```bash
just check
just build viewer --with-headless
python3 scripts/verify_e2e_and_bench.py
python3 scripts/verify_phase6_ux_reader_modes.py
python3 scripts/verify_phase8_containers_and_streaming.py
python3 scripts/verify_phase4_open_and_formats.py
python3 scripts/verify_phase5_glow_tiled_lod.py
python3 scripts/verify_viewer_ocr_translate.py
```

`[manual]`: đổi theme desktop, resize/gỡ maximize, thao tác WM — dừng và nhờ người dùng,
không dựng workaround.

---

## 14. Thứ tự & song song

```text
A → B → C → D
        ↓
        E → F → G
                ↓
                H → I → J → K
                        ↓
                        L → M → N → O
```

Có thể song song:

- `D` với `E/F`.
- `G` với `H`.
- Fixture plugin và test script chuẩn bị từ `A9`.

Điểm bắt đầu triển khai: **A1–A9** để chốt contract trước khi đụng process/UI.

---

## 15. Deferred

- Shared memory/memfd snapshot.
- Inpaint/replace source text (Editor).
- Batch OCR nhiều vùng.
- Remote translation provider mặc định.
- OCR toàn bộ document/PDF text layer.
- Plugin marketplace/update.
