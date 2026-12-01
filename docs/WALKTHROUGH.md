# Nhật ký Triển khai Dự án (`WALKTHROUGH.md`)

Nhật ký từng **Phase** của workspace `photon` (Photon Image Suite). Chỉ giữ **≤ 2 phase gần nhất**;
phase cũ được tự động chuyển sang [`archive/walkthrough-archive.md`](archive/walkthrough-archive.md)
bằng `python3 scripts/archive_walkthrough.py` (ngưỡng mặc định `220` dòng).

- Lịch sử đầy đủ: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)
- Trạng thái hiện tại: [`STATE.md`](STATE.md) · Số liệu kiểm thử: [`TEST-REPORT.md`](TEST-REPORT.md) · Việc đang dở: [`HANDOFF.md`](HANDOFF.md)

---

- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)

## Phase 10.5 — Chuẩn hoá tài liệu & Baseline `0.1.7-dev` trên `main` (`0.1.7-dev`)

- **Ngày**: 2026-12-01 · **Nhánh**: `main` @ `9603a72`
- **Mục tiêu**: Viết lại toàn bộ tài liệu cho khớp **mã nguồn thực tế**, bổ sung tài liệu cấu hình còn
  thiếu, và đo lại baseline kiểm thử sau khi L1/L2 được đưa về in-repo `path` dependency.

- **Kết quả chính**

  1. **Baseline sạch**: `cargo clean` (44 131 file / 8.1 GiB) → `python3 scripts/app.py install-dev all
     --with-headless` **PASS** (7 phút 39 giây, exit `0`); 9 wrapper `photon-*-dev` + 3 `.Dev.desktop` +
     icon đã stage vào `~/.local`. `cargo test --workspace` → **283 passed / 0 failed**.
  2. **Đo lại số liệu thực tế** thay cho ước lượng trong doc cũ:
     - `viewerctl formats` = **21 nhóm định dạng / 61 phần mở rộng / 48 MIME**.
     - `ViewerQuickActionId::ALL` = **32 mục** (thêm `Separator`, `Spring`, `ZoomGroup`, `ActionGroup`,
       `NavGroup`, `ViewModeGroup`, `QuickEdit`, `BackToManager`); config mặc định bật **19** mục.
     - MCP tool: Viewer **16** / Manager **9** / Editor **7**.
     - CLI: Viewer **37** / Manager **23** / Editor **40** lệnh cấp 1 (chưa tính dòng `help`).
  3. **Đính chính kiến trúc**: L1 (`crates/framework/fw-*`, 8 crate) và L2 (`crates/components/comp-*`,
     5 crate) nằm **trong repo**, nối bằng `path =`. `Cargo.lock` **không** chứa `photon-framework`;
     `.cargo/config.toml` chỉ đặt linker (`clang`/`lld`), **không** có `[patch]`. Mọi mô tả
     “Cargo Git dependency / `photon-framework#<sha>`” trong doc cũ đã bị loại khỏi tài liệu hiện hành.
  4. **Tài liệu viết lại / mới**:

     | Tệp | Trạng thái | Nội dung |
     |---|---|---|
     | `README.md` | viết lại | Người dùng: cài đặt, tính năng, phím tắt, `*ctl`, MCP, cấu hình, khắc phục sự cố |
     | `README.dev.md` | **mới** | Dev/agent: kiến trúc, lệnh wrapper đầy đủ, quy trình agent, automation, kiểm chứng, quy ước code |
     | `docs/CONFIG.md` | **mới** | Mọi khoá `config.json` (3 app) + mặc định + khoảng clamp, đường dẫn XDG, sandbox, biến môi trường |
     | `docs/ARCHITECTURE.md` | viết lại | 3 tầng, 8 L1 + 5 L2 + 18 L3, cổng `check_deps.py`, luồng thực thi, cơ chế lõi |
     | `docs/CLI.md` | viết lại | Đặc tả đầy đủ CLI 3 app + MCP 16/9/7 |
     | `docs/COMPONENTS.md` | viết lại | API L2 từng module, gồm `size_binding`, `size_presets`, `plugin_ui`, `clamp_dialog_rect` |
     | `docs/STATE.md` | viết lại | Trạng thái tính năng `[verified]` / `[manual]` / hoãn |
     | `docs/HANDOFF.md` | viết lại | Trạng thái phiên, quyết định, nợ mở |
     | `docs/TEST-REPORT.md` | cập nhật | §12 baseline mới; §1–§11 giữ làm bản ghi lịch sử |
     | `docs/plans/technical-debt-and-remaining-work.md` | **mới** | Backlog T1–T14 + bảng đối chiếu doc↔code |
     | `AGENTS.md`, `crates/apps/image-viewer/AGENTS.md` | cập nhật | Sơ đồ tài liệu mới; số Quick Actions đúng |

  5. **Nợ kỹ thuật phát hiện trong lúc đối chiếu** (chi tiết ở backlog): Color & Light không được nướng
     vào tệp export (T2), `EditTool::Transform` còn là dead code trong Quick Edit panel (T3),
     `window_focus.rs` còn trùng ở Viewer + Manager và chưa có `XDG_ACTIVATION_TOKEN` (T4),
     Toolbar HUD Phase 2 mới một phần (T5), Editor mới có 3/11 tool hoạt động (T7).
  6. **Hai lỗi cổng CI phát hiện khi kiểm chứng lại `HEAD`**:
     - `clippy -D warnings` **đỏ**: `manager-gui` khai báo `DesignTokens` ở cấp module nhưng chỉ dùng
       trong `#[cfg(test)]`. Đã sửa (chuyển import vào `mod tests`); `clippy --workspace --all-targets
       -- -D warnings` nay **PASS**, `cargo test -p manager-gui` 4/4.
     - `cargo fmt --check` **đỏ 13 file / 33 hunk**, toàn bộ là **nợ có sẵn** (xác minh bằng `git stash`:
       số diff không đổi). Nguyên nhân: thiếu `rust-toolchain.toml`/`rustfmt.toml`. Ghi thành **T14**,
       **không** reformat trong phiên tài liệu để tránh lẫn diff.

- **Kiểm chứng**: `[auto]` — bảng số liệu ở mục 2 lấy từ binary `dev` build tại `9603a72`; test count
  từ `cargo test --workspace`; `check_deps.py` + `clippy -D warnings` + `test` đều PASS sau khi sửa.
  Kiểm chứng giao diện bằng mắt: `[manual]` (chính sách phiên 2026-11-30 — agent không tự kiểm GUI).

---

## Phase 10.4 — Viewer Sidebar/SnapFit, Companion Apps, Grouped Quick Actions & Editor Clipboard (`0.1.7-dev`)

- **Mục tiêu**: Đồng bộ màu docked sidebar Viewer với background viewport, sửa công thức startup `AutoFit`
  tôn trọng `min_width_pt`/`min_height_pt`, bổ sung nút `Edit` + nhóm `QuickGroup`/`ActionGroup`/`NavGroup`
  cho Viewer, cấu hình Companion Applications xuyên suốt 3 app, và cơ chế Clipboard + menu chuột phải
  canvas + `Paste Options` cho Editor.
- **Kết quả chính**:
  - **Viewer Sidebar & Startup AutoFit**: Viewer right sidebar dùng `SidebarDockStyle::CardTransparent`
    trùng pixel với `bg_app` Dark (`#101214`) / Light (`#e4e7ec`); `compute_startup_window_fit_for_screen`
    bỏ sàn cứng `680/480` để tôn trọng `config.window.min_width_pt × min_height_pt` (mặc định `460×360 pt`,
    min `380×300 pt`) và tính đúng chrome sidebar/filmstrip (`0 pt` khi overlay).
  - **Viewer Quick Actions & 3-App Companion Settings**: Thêm `CompanionAppMode`/`CompanionAppSpec`
    (`fw-protocol`) + `launch_companion_app`, `setting_companion_app_row` (gắn `ui.push_id(id_salt, …)`
    tránh trùng widget ID), `PickExecutable`, `Icon::Edit`, `ClipboardService::read_rgba_image`
    (`comp-egui-kit`). Viewer thêm `Edit`, `ZoomGroup`, `ActionGroup`, `NavGroup` độc lập với từng nút lẻ;
    Manager/Viewer/Editor đều có phần **Companion Applications** (`Photon` / `System` / `Custom + Browse…`)
    và action liên ứng dụng (`Edit Image`, `Open in Image Viewer`, `Reveal in File Manager`).
  - **Editor Clipboard, Canvas Context Menu & `Paste Options`**: Thêm `SharedClipboardSlot`
    (`CopyLayer` `Ctrl+C`, `CopyMerged` `Ctrl+Shift+C`, `CutLayer` `Ctrl+X`, `PasteClipboardLayer`
    `Ctrl+V`), sửa `TiledSurface::to_bounded_rgba8` cắt sát pixel `alpha != 0`, thêm popup menu chuột
    phải trên `canvas_stage`, và thẻ `Paste Options` (`Center`, `Origin (0, 0)`, `At Cursor`, `Move Tool`,
    `New Doc from Paste`) tự bật trong tab `Tool Options` sau khi dán.
- **Kiểm chứng**: `[auto]` — `just check` (`check_deps.py` + `clippy -D warnings` + test lúc đó: **55**
  workspace test) và `cargo check --locked --workspace --all-targets` PASS; `[manual]` — build + smoke GUI
  sống cả 3 app (toolbar Viewer rộng/hẹp, menu File/Edit Editor, các tab Settings sạch cảnh báo trùng
  widget ID).

> **Ghi chú lịch sử**: bản ghi gốc của Phase 10.3 và 10.4 có nêu `Cargo.lock` khóa tới
> `photon-framework#<sha>`. Đó là đúng ở thời điểm đó; hiện L1/L2 đã nằm trong repo này (xem Phase 10.5).
