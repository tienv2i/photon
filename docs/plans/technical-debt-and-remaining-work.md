# Kế hoạch — Xử lý Nợ Kỹ thuật & Công việc còn dở (`photon`)

> **Ngày lập**: 2026-12-01 · **Cơ sở cập nhật**: `main` @ `eefe01e` (`0.1.7-dev`) · Đối chiếu trực tiếp mã nguồn & `just check`.
> **Mục đích**: Liệt kê **mọi** công việc còn nợ và đã hoàn tất trong repo này dưới dạng một backlog
> duy nhất, có thứ tự ưu tiên, phụ thuộc, tiêu chí nghiệm thu và trạng thái cập nhật theo từng đợt.

---

## 0. Hiện trạng đã kiểm chứng (cập nhật 2026-12-01)

| Hạng mục | Trạng thái thực tế | Bằng chứng |
|---|---|---|
| 3 app L3 (Viewer/Manager/Editor), 18 crate, 13 crate L1+L2 in-repo | Hoàn chỉnh, build được | `just apps`, `cargo metadata` (31 packages) |
| `cargo test --workspace` | **PASS — 54 suites, 299 passed / 0 failed** | `just check`, `docs/TEST-REPORT.md` §13 |
| `just check` (dep gate + fmt + clippy + tests) | **PASS (4/4 cổng)** | `rust-toolchain.toml` (`1.100.0`) + `rustfmt.toml` |
| `just build {viewer,manager,editor} --with-headless` | **PASS** (đủ 9 binary dev) | `docs/TEST-REPORT.md` §13 |
| Các script `verify_*` (9 script E2E + GUI OpenGL) | **9/9 PASS** trên bản `dev` (`verify_window_guard.py` đã thêm guard resize / `[manual]` VM) | `docs/TEST-REPORT.md` §13 |
| Windows (`*-{protocol,core,cli}`) | `cargo check` CI | `.github/workflows/ci.yml` |
| Windows (`*-{host,gui,headless}`), GNOME Shell thật, mac | **Tạm ngưng theo yêu cầu (T10/T11)** | `STATE.md` Giới hạn #1 |

---

## 1. Bảng tổng hợp Nợ (ưu tiên theo tác động)

| ID | Hạng mục | Mức độ | Phụ thuộc | Ước lượng |
|---|---|---|---|---|
| **T1** | Đóng nợ test Quick Edit / Export / Print (`verify_viewer_*`, `verify_phase5`) | 🔴 Cao | — | ✅ xong 2026-12-01 (`[auto]` script PASS; `[manual]` CUPS/Save-As thật) |
| **T2** | Chốt hành vi `Color & Light` khi Export/Print (nướng màu đồng bộ với preview) | 🔴 Cao | T1 | ✅ xong 2026-12-01 |
| **T3** | Dọn dead code `EditTool::Transform` & helper | 🟡 Thấp | T1 | ✅ xong 2026-12-01 |
| **T4** | Hợp nhất `window_focus::*` lên L2 `comp-egui-kit` + `xdg_activation_v1` (cả 3 app) | 🔴 Cao | sửa L2 trước | ✅ xong 2026-12-01 |
| **T5** | Hoàn thiện Viewer Toolbar HUD — Phase 2 (`Bottom`/`HUD`, anchor/delay/info chip, 0 idle) | 🟡 Vừa | — | ✅ xong 2026-12-01 |
| **T6** | Plugin OCR & Translate — Phase K (live preview), L (Dual/Vertical), M (định dạng khó), N (model lifecycle) | 🟡 Vừa | — | ⏸ Tạm ngưng theo yêu cầu (2026-12-01; UI panel + multi-region đã xong) |
| **T7** | Editor Post-9E Tools (Marquee, Crop, Brush, Eraser, Gradient, Eyedropper, Text, Shape) | 🔴 Cao | — | ⏸ Tạm ngưng theo yêu cầu (2026-12-01) |
| **T8** | Manager Batch & Plugins | 🟡 Vừa | T9 | ⏸ Tạm ngưng theo yêu cầu (2026-12-01) |
| **T9** | L1 Child Process Supervisor + Flow Control (RFC rồi triển khai) | 🔴 Cao (kiến trúc) | RFC | ⏸ Tạm ngưng theo yêu cầu (2026-12-01) |
| **T10** | Windows IPC (`fw_ipc::server` cho `not(unix)`) → mở khóa `*-host/gui/headless` trên Windows | 🟡 Vừa | L1 | ⏸ Tạm ngưng theo yêu cầu (2026-12-01) |
| **T11** | Kiểm chứng GUI trên GNOME Shell thật + Windows 10/11 native | 🟡 Vừa | T10 | ⏸ Tạm ngưng theo yêu cầu (2026-12-01) |
| **T12** | Hạ tầng test: `magick`/poppler trong CI, guard `debug resize` chống cửa sổ bị thu nhỏ (`verify_window_guard.py`) | 🟢 Thấp | — | ✅ xong 2026-12-01 |
| **T13** | Viết lại tài liệu: `README.md` + `README.dev.md` + `docs/` | 🟢 Thấp | — | ✅ xong 2026-12-01 |
| **T14** | `cargo fmt --all -- --check` + `rust-toolchain.toml` + `rustfmt.toml` + CI `imagemagick` | 🔴 Cao (chặn CI) | — | ✅ xong 2026-12-01 |
| **T15** | Sửa co giãn `comp-egui-kit::dialogs` + `SizeBinding` + chuẩn hoá `viewer/export_dialog.rs` | 🔴 Cao | — | ✅ xong 2026-12-01 |
| **T16** | Truy xung đột phím tắt 3 app + `CropDraft`/`crop_xy_row` + Manhwa `Ctrl + Scroll` zoom | 🔴 Cao | T15 | ✅ xong 2026-12-01 |
| **T17** | Sửa lỗi & tái thiết kế UI OCR & Translate (`region_panel.rs` `[Region \| Pointer]`, 4 ComboBox, split box, multi-region) | 🔴 Cao | — | ✅ xong 2026-12-01 |
| **T18** | Thêm `Apply`/`Reset` cho Light & Color (`color_panel.rs`) + `save_edited_in_place` + nướng Export | 🔴 Cao | T15 | ✅ xong 2026-12-01 |
| **T19** | Đồng bộ Settings 3 app (mở rộng `DEFAULT_SETTINGS_WIDTH=620`, GPU/MinSize/Pin/Spring/Fill/CustomFile/Print) | 🟡 Vừa | T15 | ✅ xong 2026-12-01 |
| **T20** | Promote dùng chung L2/L1 (`ThumbnailTexturePool`, `format_bytes`, `CommonUiPrefs`, `StagedSettingsDraft`, Overflow, `fw-*`) | 🟡 Vừa | T15, T19 | ✅ xong 2026-12-01 |
| **T21** | **Cập nhật lại toàn bộ Document & Spec** (`AGENTS.md`, `docs/*`) sau từng đợt | 🔴 Cao (bắt buộc) | Sau mỗi đợt | ✅ xong 2026-12-01 |
| **T22** | Thống nhất auto-close menu Options (`stay_open_ids: &[]`, `trailing_check: true`) đồng bộ cả 3 app | 🟡 Vừa | — | ✅ xong 2026-12-01 |
| **T23** | Tab Settings `Plugins` thống nhất 3 app (bật/tắt, cài từ thư mục, gỡ bỏ, per-plugin modal + download model AI) | 🔴 Cao | — | ✅ xong 2026-12-01 |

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

### T5 — Viewer Toolbar HUD (Phase 2) — ✅ Hoàn tất 2026-12-01

**Nguồn**: `docs/plans/viewer-toolbar-hud.md` §3.3, §4.

- [x] `ToolbarConfig` (`placement`/`hud_anchor`/`hud_visibility`/`hud_auto_hide_ms`/`hud_show_info_chip`)
  + `sanitized()` clamp `300..=5000`; helper `apply_appearance_to` dùng chung.
- [x] Placement `Bottom`: zone trên status bar, `popup_menu_with_options` mở lên trên, fit inset dưới (`STATUSBAR_HEIGHT + bar_height`).
- [x] `HUD`: visibility resolver (`Always` / `AutoHide` theo pointer/timer `Ctrl+Shift+T`), **0 idle repaint** khi ẩn, rounded pill, chỉ chặn pointer trong `pill` rect.
- [x] Collision clamp tránh filmstrip overlay/docked, status bar, docked sidebar và edge-nav zones + unit test rect.
- [x] Settings UI: `segmented_control [Top | Bottom | HUD]` + các row HUD (disabled khi `!= HUD`) + test dirty/Cancel/Restore Default.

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

**Kế hoạch liên quan trong `docs/plans/`** (7 kế hoạch cũ đã xong được lưu trữ tại [`docs/archive/plans/`](../archive/plans))

| Tệp | Trạng thái |
|---|---|
| [`architecture-settings-and-ux-polish-plan.md`](architecture-settings-and-ux-polish-plan.md) | Hợp nhất từ `photon_architecture_and_settings_plan.md` — mở (**T15–T21**) |
| [`viewer-ocr-translate-plugin-plan.md`](viewer-ocr-translate-plugin-plan.md) | Phase A–J + O ✅ · K/L/M(còn lại)/N còn nợ (**T6**) |
| [`viewer-quick-edit-test-debt.md`](viewer-quick-edit-test-debt.md) | Nợ test còn mở (**T1**) |
| [`viewer-toolbar-hud.md`](viewer-toolbar-hud.md) | Phase 1 ✅ · Phase 2 còn nợ (**T5**) |
| [`wayland-xdg-activation-plan.md`](wayland-xdg-activation-plan.md) | Chưa triển khai (**T4** — đã cập nhật theo monorepo) |
| `docs/archive/plans/{photon-project-plan-v6,plan-phase-3,phase-9-*,viewer-plugin-engine-plan,post-phase-9-backlog}.md` | Đã hoàn tất / lưu trữ (`post-phase-9` mục #3 chuyển thành **T9**) |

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

### T15–T20 — Kế hoạch Kiến trúc, Đồng bộ Settings/Dialog & 6 Nhóm Sửa lỗi UX

**Nguồn chi tiết**: [`architecture-settings-and-ux-polish-plan.md`](architecture-settings-and-ux-polish-plan.md).

- **T15**: Sửa co giãn `comp-egui-kit::dialogs` (`id_salt` tách `title`, `ui.set_width` giãn theo `available_width()`, `preferred_size` vs `clamp_dialog_rect`, `Key::Escape`, `dialog_rect`, `color_picker_dialog` clamp), sửa `SizeBinding` (`edit_buf`, lock mặc định), và chuẩn hoá `viewer/export_dialog.rs`.
- **T16**: Truy xung đột phím tắt 3 app (`ctx.egui_wants_keyboard_input()` ở Viewer, `shortcuts_modal_open` ở Manager, đồng bộ bảng phím tắt, `!shift`/`!alt`, Editor `Plus || Equals`), sửa `CropDraft` (`SizeBinding` không recreate mỗi frame) + `crop_xy_row` (`add_enabled`), và sửa Manhwa `Ctrl + Scroll` zoom (`ScrollArea::both()`, khóa wheel khi giữ Ctrl, zoom-anchored scroll compensation, đồng bộ `[0.2, 6.0]`).
- **T17**: Sửa lỗi & tinh gọn UI OCR & Translate (`viewer/main.rs` floating clone đánh rơi `region_draft`/`region_params`, nút `"Run"` chết, `preferred_plugin`, lặp `ocr_blocks`, `Queued` hint, bỏ Double Card Chrome, dùng `plugin_ui::param_control` + `segmented_control_sized` + `setting_toggle_row`, rút gọn copy).
- **T18**: Thêm nút `Apply` & `Reset` cho `color_panel.rs` qua `save_edited_in_place` (`.bak` → ghi đè nguyên tử → reload ảnh) và nối `ViewerColorAdjust` thật khi Export/Print (gộp giải quyết **T2**).
- **T19**: Đồng bộ Settings 3 app (Editor `GPU Acceleration` + `Min Window Size`, gỡ dead code `open_canvas_bg_picker`, Manager `Pin`/`Spring`/`OrganizerHeight::Fill`, Editor `Spring`/`OrganizerHeight::Fill`, `FontChoice::CustomFile` UI, nhãn `"High Quality"`), kiểm tra `To Top`/`To Bottom`, thêm Quick Action `Print`, gỡ trùng `"ws-more-print"`.
- **T20**: Promote hạ tầng dùng chung xuống L2/L1 (`ThumbnailTexturePool` cho Viewer, `format_bytes`, `SemanticCollector::push_node`, `CommonUiPrefs`, `StagedSettingsDraft`, Quick Actions Overflow Engine, `PendingDialog` scrim, `VolumeIoGate`, `ThumbKey` RAM LRU + negative cache, `fw-protocol` `CommonAppearanceConfig`, `fw-storage` identity/config helpers, `fw-cli` flags/boilerplate).

### T21 — Cập nhật lại Document & Spec

Sau khi hoàn tất từng đợt, cập nhật đồng bộ: `AGENTS.md`, `crates/components/AGENTS.md`, `README.md`, `README.dev.md`, `docs/{ARCHITECTURE,CLI,CONFIG,COMPONENTS,STATE,TEST-REPORT,WALKTHROUGH,HANDOFF}.md`, và ledger trong `docs/plans/*`.

### T22 — Đồng bộ Options Menu Auto-Close & Settings Tab `Plugins` (`T23`) — ✅ Hoàn tất 2026-12-01

- **Options Menu Auto-Close đồng bộ 3 app (`AGENTS.md` §4 Rule #7)**: mọi menu Options/Workspace/Overflow/Popover ở Viewer (`viewer_workspace_popup`, `color_panel_options`, `viewer_reader_options`, `ocr_panel_options_popover`, `toolbar_overflow`), Manager (`manager_workspace_popup`, `manager_menubar_popup`, `manager_header_overflow`), và Editor (`editor_appearance_popover`, `editor_desktop_menu`, `editor_quick_overflow`, `editor_tool_flyout`) thống nhất truyền `stay_open_ids: &[]` cùng `trailing_check: true` và `trigger_rect` để tự động đóng menu ngay sau khi chọn tính năng.
- **Settings Width & Plugins Tab (`T23`)**: tăng `DEFAULT_SETTINGS_WIDTH = 620.0` (`comp-egui-kit/src/settings_shared.rs`) để 5 tab Settings vừa đủ không bị cắt khi vừa mở dialog; đồng bộ Tab `Plugins` (index 4) trên cả 3 app với `PluginSettingsHost`, cài từ thư mục/gỡ bỏ/bật tắt (`plugins_state.json`) và modal Settings từng plugin (`Order::Tooltip`) hỗ trợ tải/huỷ/xoá AI model & cấu hình tham số.

### Trạng thái Tạm ngưng theo yêu cầu (2026-12-01)

- **⏸ Đã tạm ngưng theo chỉ đạo của người dùng**: `T6` (OCR/Translate Phase K/L/M/N), `T7` (Editor Post-9E Tools), `T8` (Manager Batch & Plugins), `T9` (L1 Child Process Supervisor), `T10` (Windows IPC `fw_ipc::server`), `T11` (GNOME Shell thật & Windows native GUI).
- **Đã hoàn tất & kiểm chứng**: `T1`, `T2`, `T3`, `T4`, `T5`, `T12` (`verify_window_guard.py`), `T13`, `T14`, `T15`, `T16`, `T17` (gồm tái thiết kế UI OCR & Translate + multi-region list), `T18`, `T19`, `T20`, `T21`, `T22`, `T23` — `just check` (4/4 cổng, `54` suites / `299` tests PASS) và `9/9` script E2E `verify_*.py` PASS trên bản `dev`.
