# Kế hoạch — Xử lý Nợ Kỹ thuật & Công việc còn dở (`photon`)

> **Ngày lập**: 2026-12-01 · **Cơ sở**: `main` @ `9603a72` (`0.1.7-dev`) · Đối chiếu trực tiếp mã nguồn.
> **Mục đích**: Liệt kê **mọi** công việc chưa hoàn thành trong repo này dưới dạng một backlog
> duy nhất, có thứ tự ưu tiên, phụ thuộc, tiêu chí nghiệm thu và ước lượng công sức — để người
> dùng chọn hướng đi thay vì chỉ có một danh sách rời rạc.

---

## 0. Hiện trạng đã kiểm chứng (điểm xuất phát)

| Hạng mục | Trạng thái thực tế | Bằng chứng |
|---|---|---|
| 3 app L3 (Viewer/Manager/Editor), 18 crate, 13 crate L1+L2 in-repo | Hoàn chỉnh, build được | `just apps`, `cargo metadata` (31 packages) |
| `cargo test --workspace` | PASS — **283 passed / 0 failed** | `docs/TEST-REPORT.md` §12 |
| `just check` (dep gate + fmt + clippy + tests) | PASS | `python3 scripts/check_deps.py` |
| `just install-dev all --with-headless` (bản dev) | Đã chạy lại từ `cargo clean` ngày 2026-12-01 (7m39s, exit 0) | `docs/TEST-REPORT.md` §12 |
| Các script `verify_*` (10 script) | PASS trên máy có WM đủ lớn; **một số script fail trên VM cửa sổ bị thu nhỏ** | `docs/TEST-REPORT.md` §2–§11 |
| Windows (`*-{protocol,core,cli}`) | `cargo check` CI | `.github/workflows/ci.yml` |
| Windows (`*-{host,gui,headless}`), GNOME Shell thật, mac | **Chưa** | `STATE.md` Giới hạn #1 |

---

## 1. Bảng tổng hợp Nợ (ưu tiên theo tác động)

| ID | Hạng mục | Mức độ | Phụ thuộc | Ước lượng |
|---|---|---|---|---|
| **T1** | Đóng nợ test Quick Edit / Export / Print (chạy 3 script + 4 nhóm `[manual]`) | 🔴 Cao | — | 0.5–1 ngày (agent) + 0.5 ngày (user GUI) |
| **T2** | Chốt hành vi `Color & Light` khi Export/Print (nướng màu hay chỉ preview) | 🔴 Cao | T1 | 0.5–1 ngày |
| **T3** | Dọn dead code `EditTool::Transform` & helper | 🟡 Thấp | T1 | 0.25 ngày |
| **T4** | Hợp nhất `window_focus::*` lên L2 `comp-egui-kit` + `xdg_activation_v1` (cả 3 app) | 🔴 Cao | sửa L2 trước | 3–4 ngày |
| **T5** | Hoàn thiện Viewer Toolbar HUD — Phase 2 (`Bottom`/`HUD`, anchor/delay/info chip) | 🟡 Vừa | — | 3–5 ngày |
| **T6** | Plugin OCR & Translate — Phase K (live preview), L (Dual/Vertical), M (định dạng khó), N (model lifecycle) | 🟡 Vừa | — | 8–12 ngày |
| **T7** | Editor Post-9E Tools (Marquee, Crop, Brush, Eraser, Gradient, Eyedropper, Text, Shape) | 🔴 Cao | — | 15–25 ngày |
| **T8** | Manager Batch & Plugins | 🟡 Vừa | T4 (worker cô lập) | 8–12 ngày |
| **T9** | L1 Child Process Supervisor + Flow Control (RFC rồi triển khai) | 🔴 Cao (kiến trúc) | RFC | 10–20 ngày |
| **T10** | Windows IPC (`fw_ipc::server` cho `not(unix)`) → mở khóa `*-host/gui/headless` trên Windows | 🟡 Vừa | L1 | 5–8 ngày |
| **T11** | Kiểm chứng GUI trên GNOME Shell thật + Windows 10/11 native | 🟡 Vừa | T10 (Windows) | 2–3 ngày |
| **T12** | Hạ tầng test: `magick`/poppler trong CI, script verify chống cửa sổ bị thu nhỏ | 🟢 Thấp | — | 1–2 ngày |
| **T13** | Viết lại tài liệu: `README.md` + `README.dev.md` + `docs/` | 🟢 Thấp | — | ✅ xong 2026-12-01 |
| **T14** | `cargo fmt --all -- --check` **đỏ ở `HEAD`** (13 file / 33 hunk) — thiếu `rustfmt.toml` + ghim toolchain; CI step *Format check* fail | 🔴 Cao (chặn CI) | — | 0.5 ngày (clippy đã sửa ✅; fmt còn nợ) |

---

## 2. Chi tiết từng hạng mục

### T1 — Đóng nợ test Quick Edit / Export / Print

**Nguồn**: `docs/plans/viewer-quick-edit-test-debt.md` §2, §3.

**Việc phải làm**
1. Chạy và ghi kết quả (agent làm được):
   - [ ] `python3 scripts/verify_viewer_quick_edit_export.py`
   - [ ] `python3 scripts/verify_viewer_ocr_translate.py`
   - [ ] `python3 scripts/verify_phase5_glow_tiled_lod.py`
2. Ghi kết quả vào §1 ledger (PASS/FAIL kèm số liệu) và tick checkbox.
3. Bàn cho user 4 nhóm kiểm tra GUI tay (§3.1 layout, §3.2 binder Width/Height/Ratio, §3.3 LoRA
   presets, §3.4 dialog vs title bar, §3.6/§3.7 invariant) — agent **không tự test GUI** theo
   chính sách phiên 2026-11-30.

**Tiêu chí xong**: cả 3 script PASS, ledger §2/§3 tick hết hoặc ghi rõ `[manual] đã xác nhận`.

---

### T2 — Chốt hành vi Color & Light khi Export/Print

**Nguồn**: `viewer-quick-edit-test-debt.md` §4.

**Vấn đề**: `ViewerEditRequest::color` tồn tại, nhưng GUI gửi `color: None` ở mọi call site và
`ColorAdjustParams` nằm ở `viewer-gui`, không ở `ViewerCore`.

**Hai phương án — cần user chon**
- **(A) Nướng màu khi export**: chuyển `ColorAdjustParams`/`ColorAdjustLut` từ GUI xuống
  `viewer-core` (hoặc `comp-image` — **đã có** `ColorAdjustParams`/`ColorAdjustLut` ở L2), GUI
  truyền params thật; cập nhật journal checksum & DTO `color`; test round-trip export.
- **(B) Chỉ preview**: giữ nguyên luồng, thêm dòng ghi chú rõ trong dialog `Export / Print`
  (“Color & Light chỉ hiển thị, không áp vào tệp xuất”) và gỡ nhánh `color` khỏi DTO nếu không dùng.

**Tiêu chí xong**: mọi call site GUI có hành vi đúng như tài liệu; có ít nhất 1 test/verify chứng
minh tệp xuất khớp preview (A) hoặc dialog hiển thị đúng cảnh báo (B).

---

### T3 — Dọn dead code `EditTool::Transform`

`viewer-gui/src/components/quick_edit_panel.rs` còn `#[allow(dead_code)]` cho `EditTool::Transform`
và helper. Xoá nếu không caller; nếu giữ thì thêm test phủ nhánh phân loại committed ops.

---

### T4 — Wayland `xdg_activation_v1` + gom `window_focus` lên L2

**Nguồn**: `docs/plans/wayland-xdg-activation-plan.md`.

**Hiện trạng kiểm chứng lại (2026-12-01)**
- `image-viewer/gui/src/window_focus.rs` và `image-manager/gui/src/window_focus.rs` **vẫn tồn tại**
  và trùng gần như hoàn toàn → chưa gom lên L2.
- `image-editor/gui` **chưa** dùng `WindowFocusHelper`.
- L2 `crates/components/comp-egui-kit/src/` **chưa có** `window_focus.rs`;
  `launch_companion_app` **chưa** truyền `XDG_ACTIVATION_TOKEN`.

**Các bước**
1. **L2 (`crates/components/comp-egui-kit`)**: thêm `window_focus::{WindowFocusHelper,
   PendingActivationTokenSlot}` + `WaylandActivation::{request_activation_token, activate}`;
   `launch_companion_app_with_activation` gắn `XDG_ACTIVATION_TOKEN`. Không kéo `eframe`/`winit`.
2. **L3**: xoá 2 file trùng; dùng L2 ở cả 3 app; nối `EditorCommand::ActivateWindow`.
3. **Kiểm chứng**: `just check`; `[manual]` trên KDE Plasma Wayland (Manager→Viewer/Editor,
   Viewer→Manager, fallback `RequestUserAttention` khi không có token).

**Tiêu chí xong**: không còn file `window_focus.rs` trong L3; 3 app đều được activate trên Wayland;
`check_deps.py` PASS.

---

### T5 — Viewer Toolbar HUD (Phase 2)

**Nguồn**: `docs/plans/viewer-toolbar-hud.md` §3.3, §4.

**Đã có**: cỡ icon 4 preset, `ToolbarMetrics`, `Spring`, `ViewModeGroup`.
**Còn nợ**
- [ ] `ToolbarConfig` (`placement`/`hud_anchor`/`hud_visibility`/`hud_auto_hide_ms`/`hud_show_info_chip`)
  + `sanitized()` clamp; migrate `appearance.toolbar_icon_size`.
- [ ] Placement `Bottom`: zone trên status bar, overflow mở lên trên, fit inset dưới.
- [ ] HUD: visibility resolver (docked theo ảnh che; HUD theo pointer/timer), repaint **0 idle**.
- [ ] Collision clamp với filmstrip overlay/status/edge-nav.
- [ ] Settings UI: `segmented_control [Top | Bottom | HUD]` + các row HUD (disabled khi ≠ HUD) +
  semantic id cho `ui-tree`.
- [ ] Test dirty/Cancel từng field (helper `apply_appearance_to` dùng chung).
- [ ] Screenshot `[auto]` 4 size × 3 placement, Dark/Light, `1920×988` & `1200×775`.

**Tiêu chí xong**: acceptance criteria §6 của plan tất cả PASS.

---

### T6 — Plugin OCR & Translate (Phase K/L/M/N)

**Nguồn**: `docs/plans/viewer-ocr-translate-plugin-plan.md` §11.

| Phase | Trạng thái | Việc chính | Công sức |
|---|---|---|---|
| **K — Live preview** | Chưa (constants `PREVIEW_DEBOUNCE_MS=180`, `PREVIEW_MOVE_EPSILON_PT=8` đã có) | Debounce 180 ms, ngưỡng đổi vùng 8 px, supersede job cũ, badge preview/full, đo idle `0` repaint | M (3–4 ngày) |
| **L — Dual & Vertical** | Chưa | `PageHit` + gutter split, merge order RTL/LTR, multi-source crop, overlay map ngược từng page, vertical segment mapping, tiled snapshot, oversized chunking, E2E 3 reader mode | L (5–6 ngày) |
| **M — Định dạng khó** | Một phần (virtual `.cbz/.zip/.pdf` đã PASS) | JP2 smoke, HEIC snapshot + lazy codec, EXIF orientation snapshot, error khi decode unavailable, regression phase 4/8 | S–M (1–2 ngày) |
| **N — Model lifecycle** | Chưa | State init OCR/Translate, init từng stage, idle shutdown, cancel khi init, crash isolation, giới hạn `1 full + 1 preview` | M (2–3 ngày) |

**Phụ thuộc**: không bắt buộc T9, nhưng Phase N sạch hơn nếu T9 (supervisor) có sẵn.

---

### T7 — Editor Post-9E Tools

**Hiện trạng kiểm chứng**: `editor-protocol` có `EditorTool::{SelectRect, Crop, Brush, Eraser,
Gradient, Eyedropper, Text, Shape}` nhưng `is_implemented_phase9()` **chỉ trả true cho
`Move | Hand | Zoom`** → mọi tool còn lại bị disable kèm tooltip “Post-Phase 9”.

**Đề xuất chia nhỏ theo giá trị/độ rủi ro**
1. **T7a — Rectangular Marquee + Crop** (`SelectRect`, `Crop`): selection model trong
   `editor-core`, marching-ants overlay, `CropDocument` ghi `TilePixelDelta` + `gesture_id`
   (tái dùng Undo/Redo). Công sức M–L. **Làm trước** vì mở khoá transform/di chuyển vùng chọn.
2. **T7b — Brush / Eraser**: `BrushEngine` (size/hardness/spacing/opacity), stamp trên
   `TiledSurface`, gộp bằng `gesture_id` khi kéo liên tục, `CompositorWorker` chỉ recomposite tile
   bẩn. Công sức L.
3. **T7c — Gradient / Eyedropper**: gradient linear/radial trên layer, eyedropper đọc pixel qua
   compositor. Công sức M.
4. **T7d — Text (vector) / Shape**: tái dùng `LayerKind::Text`/`Vector` placeholder trong protocol,
   renderer text qua `fontique`/`egui` text shaping. Công sức L.

**Tiêu chí xong (chung)**: `is_implemented_phase9` bật đúng tool; `verify_phase9_editor.py` PASS;
`0` idle GPU uploads; journal replay `0` divergences; mỗi tool có test pixel-exact.

---

### T8 — Manager Batch & Plugins

Tạm hoãn có chủ đích từ Phase 7. Hướng: pipeline batch (resize/convert/rename/export) chạy qua
worker cô lập; plugin action theo `manager` dùng cùng contract plugin L1.
**Khuyến nghị**: chờ **T9** (supervisor) để có worker cô lập/backpressure chuẩn, tránh phải viết
ad-hoc rồi refactor.

---

### T9 — L1 Child Process Supervisor & Cross-System Flow Control

**Nguồn**: `post-phase-9-backlog.md` #3 (chưa RESOLVED).

**Lộ trình**
- **Bước A**: viết RFC `docs/plans/l1-process-supervisor-rfc.md` (đặt trong `fw-shell`/`fw-runtime`
  hay crate mới), trait + wire contract trong `fw-protocol`. **Bắt buộc trước khi sửa L1.**
- **Bước B**: triển khai lifecycle: spawn có resource limit, readiness handshake, heartbeat +
  restart policy (backoff/circuit breaker), graceful shutdown (`IPC Shutdown → SIGTERM → SIGKILL`),
  orphan prevention (`PR_SET_PDEATHSIG` / parent-death pipe, Windows Job Object).
- **Bước C**: job lease/cancel token xuyên tiến trình, bounded backpressure (credit/queue),
  state barrier (`wait_ready`/`handoff_open`/`sync_ack`), observability vào `fw-observe`
  (PID/RSS/queue depth/restart count) + CLI/MCP.
- **Bước D**: tích hợp `Manager ↔ Viewer ↔ Editor` và out-of-process codec/plugin worker.

**Kiểm chứng**: test crash recovery, orphan cleanup, graceful shutdown timing, cancel &
backpressure; `check_deps.py` vẫn PASS (L1 `0%` GUI).

---

### T10 — Windows IPC (`fw_ipc::server` cho `not(unix)`)

Mở khoá `*-{host,gui,headless}` trên Windows để CI kiểm `cargo check` và chạy app native.
Hiện CI Windows chỉ check 9 crate `*-{protocol,core,cli}`.

---

### T11 — Kiểm chứng GUI đa môi trường

- GNOME Shell thật (Wayland + X11) — hiện chỉ mô phỏng `GDK_SCALE=2`.
- Windows 10/11 native (sau T10).
- Ghi kết quả + screenshot vào `docs/TEST-REPORT.md`.

---

### T12 — Hạ tầng test

- CI cài `imagemagick` (để chạy `verify_phase4_open_and_formats.py`) và `poppler-utils` (đã có).
- Các script verify GUI đang fail trên VM có cửa sổ thu nhỏ (`529×414`): thêm guard
  `debug resize` trước khi chụp, hoặc skip có báo cáo thay vì fail. **Không** dựng workaround Xvfb
  theo AGENTS.md §2.1 — chỉ đánh dấu `[manual]` + lý do.

---

### T13 — Tài liệu

**Trạng thái: ✅ hoàn tất 2026-12-01** (bảng đối chiếu bên dưới giữ lại làm bản ghi lỗi đã sửa).

Đã viết lại / tạo mới: `README.md`, `README.dev.md`, `docs/{ARCHITECTURE,CLI,CONFIG,COMPONENTS,STATE,
HANDOFF,TEST-REPORT,WALKTHROUGH}.md`, `AGENTS.md`, `docs/plans/viewer-plugin-engine-plan.md`.
Theo dõi tài liệu lệch mã nguồn về sau: thêm mục vào §2 của `README.dev.md` khi thay đổi hợp đồng
công khai (config, CLI, MCP).

**Sai lệch đã kiểm chứng giữa tài liệu và mã nguồn (đã sửa khi viết lại docs)**

| Tài liệu | Nói | Thực tế (2026-12-01) |
|---|---|---|
| `docs/ARCHITECTURE.md` L3 | L1/L2 lấy qua **Cargo Git dependency** | `Cargo.toml` dùng `path = "crates/framework/..."` — **in-repo monorepo**; `Cargo.lock` không có mục `photon-framework`; `.cargo/config.toml` chỉ đặt linker (`clang`/`lld`) |
| `docs/HANDOFF.md` §1 | Repo ở `/home/huynhat/Projects/photon` | Thực tế `/mnt/sdd-data/Projects/photon` (qua symlink `~/Projects`) |
| `docs/CLI.md` §3 | “**12 Tools**” MCP viewer | **16** tool: `*_status/capabilities/query/dispatch/filmstrip/screenshot/ui_tree/diagnostics/plugins/region_job/edit/export/print/printers/resize_window/window_control` |
| `docs/CLI.md` §4 | Manager MCP 8 tool | **9** (thêm `manager_config`) |
| `docs/CLI.md` §5 | Editor MCP 6 tool | **7** (thêm `editor_config`) |
| `README.md` | “Quick Actions **24** mục” | `ViewerQuickActionId::ALL` có **32** mục (gồm `Separator`, `Spring`, `ZoomGroup`, `ActionGroup`, `NavGroup`, `ViewModeGroup`, `QuickEdit`, `BackToManager`) |
| `docs/STATE.md` | “Quick Actions tách lẻ **31** mục” | Cùng lý do trên — **32** |
| `docs/HANDOFF.md` §5 | `cargo test` **139 pass**; §6 ghi **55** | Hai số liệu mâu thuẫn; đo lại trên `main` @ `9603a72` → **283 passed / 0 failed** |
| `docs/HANDOFF.md` §7 | Nhánh `feat/viewer-plugin-engine` “chưa push” | **Đã** push: `origin/feat/viewer-plugin-engine` = `179af1b`; đã gộp vào `main` |
| `docs/plans/viewer-plugin-engine-plan.md` | “Kế hoạch, **chưa triển khai**” | Phase 1 **đã** triển khai (hợp đồng ở `fw-protocol`, discovery/process ở `fw-shell`; xem `viewer-ocr-translate-plugin-plan.md`) |
| `docs/WALKTHROUGH.md` | Giữ 2 phase, Phaser 10.3 bị xoá hẳn | Phase 10.3 đã chuyển vào `docs/archive/walkthrough-archive.md` |

Ngoài ra `docs/COMPONENTS.md` thiếu các L2 mới — nay đã có đủ: `size_binding`, `size_presets`,
`plugin_ui`, `clamp_dialog_rect` (mục `window_focus` sẽ bổ sung khi T4 xong).

**Kế hoạch liên quan trong `docs/plans/`**

| Tệp | Trạng thái |
|---|---|
| `viewer-plugin-engine-plan.md` | Phase 1 ✅ đã triển khai |
| `viewer-ocr-translate-plugin-plan.md` | Phase A–J + O ✅ · K/L/M/N còn nợ (T6) |
| `viewer-quick-edit-test-debt.md` | Nợ test còn mở (T1) |
| `viewer-toolbar-hud.md` | Phase 1 ✅ · Phase 2 còn nợ (T5) |
| `wayland-xdg-activation-plan.md` | Chưa triển khai (T4) |
| `post-phase-9-backlog.md` | Còn nợ `#3` supervisor (T9) |
| `phase-9-*.md` | ✅ đã triển khai (9A–9E) |

---

### T14 — `cargo fmt` đỏ ở `HEAD`, thiếu ghim toolchain

**Bằng chứng (2026-12-01, `main` @ `9603a72`):**

```text
$ cargo fmt --all -- --check   # exit 1
Diff in .../image-viewer/core/src/edit.rs:389
Diff in .../image-viewer/core/src/lib.rs:1940
Diff in .../image-viewer/gui/src/components/canvas_stage.rs:275 (x8)
...
→ 13 file, 33 hunk
```

**Nguyên nhân:** repo **không có** `rustfmt.toml` hay `rust-toolchain.toml`, nên mỗi máy và mỗi lần
CI (`dtolnay/rust-toolchain@stable`) dùng một `rustfmt` khác nhau. Local đang là `rustfmt 1.11.0`
(`rustc 1.100.0`); một số quy tắc gộp/ngắt dòng của rustfmt đã đổi giữa các bản, nên `HEAD` sạch theo
bản cũ nhưng đỏ theo bản mới. Không phải hồi quy do phiên tài liệu — kiểm chứng bằng `git stash`:
số diff giữ nguyên 33.

**Cách xử lý (theo thứ tự):**

1. Thêm `rust-toolchain.toml` ghim `channel = "1.100.0"` + `components = ["rustfmt", "clippy"]`; đổi CI
   từ `dtolnay/rust-toolchain@stable` sang đọc file này (`@master` vẫn tôn trọng `rust-toolchain.toml`).
   Lưu ý `Cargo.toml` đặt `rust-version = "1.95"` (MSRV) — ghim toolchain CI ở mức ≥ 1.95 và ≥ bản
   đã format, để MSRV không bị kéo lên ngoài ý muốn.
2. Chạy `cargo fmt --all` **một lần duy nhất** trên toolchain đã ghim, commit riêng
   (`style: format workspace with pinned rustfmt`) để diff không lẫn với thay đổi chức năng.
3. `cargo fmt --all -- --check` **đã có** trong `just check` (cùng `check_deps.py` → `fmt` → `clippy` → `test`),
   và CI chạy đúng 4 bước đó. Vì vậy ở `HEAD` cả `just check` lẫn CI đều đỏ ngay bước *Format check* —
   `clippy`/`test` vẫn xanh nhưng không bao giờ chạy tới.
4. (Tuỳ chọn) `rustfmt.toml` với `edition = "2024"` + `max_width = 100` để ổn định lâu dài.

**Lưu ý:** đừng trộn bước 2 vào PR chức năng — 13 file × 33 hunk sẽ che mất diff thật.

---

## 4. Đề xuất thứ tự thực hiện

```text
Đợt 0 (chặn CI — 0.5 ngày, làm ngay)
  T14 (ghim toolchain + format toàn repo + sửa clippy `DesignTokens` ở manager-gui)

Đợt 1 (đóng nợ đang mở — 1 tuần)
  T1 → T2 → T3  (Quick Edit/Export/Print, quyết Color & Light, dọn dead code)
  T12 (siết hạ tầng test song song)

Đợt 2 (nền tảng chung — 1–2 tuần)
  T4 (Wayland activation + gom window_focus lên L2)  →  T5 (Toolbar HUD Phase 2)

Đợt 3 (tính năng lớn — chọn một nhánh)
  (A) T7a → T7b → T7c → T7d   (Editor tools: giá trị người dùng cao nhất)
  (B) T6 K → L → M → N        (Viewer OCR/Translate hoàn chỉnh)
  (C) T9 RFC → Bước B/C/D     (L1 supervisor, mở khoá T8 và worker cô lập)

Đợt 4 (mở rộng nền tảng)
  T10 → T11 (Windows/GNOME) , T8 (Manager Batch, sau T9)
```

**Khuyến nghị**: Đợt 1 phải xong trước mọi thứ khác vì đang có script/feature “treo” chưa được
chứng minh. Sau đó chọn **(A) Editor tools** nếu ưu tiên trải nghiệm người dùng, **(C) L1 supervisor**
nếu ưu tiên độ bền kiến trúc — vì (C) mở khoá Batch/Plugin workers và plugin isolation.

---

## 5. Câu hỏi cần chốt với người dùng

1. T2: nướng màu khi export (A) hay chỉ preview kèm cảnh báo (B)?
2. Đợt 3: đi **Editor tools**, **OCR/Translate**, hay **L1 supervisor** trước?
3. Có mở rộng mục tiêu sang **Windows native** ngay (T10–T11) hay giữ Linux-first?
4. Có tiếp tục chính sách “agent không tự test GUI” (mọi kiểm GUI do user) không?
