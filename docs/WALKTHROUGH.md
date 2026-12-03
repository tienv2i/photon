# Nhật ký Triển khai Dự án (`WALKTHROUGH.md`)

Nhật ký từng **Phase** của workspace `photon` (Photon Image Suite). Chỉ giữ **≤ 2 phase gần nhất**;
phase cũ được tự động chuyển sang [`archive/walkthrough-archive.md`](archive/walkthrough-archive.md)
bằng `python3 scripts/archive_walkthrough.py` (ngưỡng mặc định `220` dòng).

- Lịch sử đầy đủ: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)
- Trạng thái hiện tại: [`STATE.md`](STATE.md) · Số liệu kiểm thử: [`TEST-REPORT.md`](TEST-REPORT.md) · Việc đang dở: [`HANDOFF.md`](HANDOFF.md)

---

- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)

## Phase 10.6 — Editor Masked Layer chuẩn Photoshop, Layer/Tab Context Menus & Rename Tab/File/Layer (`0.1.7-dev`)

- **Ngày**: 2026-12-03 · **Nhánh**: `main`
- **Mục tiêu**: Hoàn thiện cơ chế Masked Layer chuẩn Photoshop (focus `Pixels`/`Mask`, `Reveal/Hide All & Selection`, `Link/Unlink`, `Apply`, `Invert`, `Transfer` 0-byte CoW, `Solo`/`Rubylith`), menu chuột phải 3 ngữ cảnh trên Layers Panel + Tab Bar context menu + đổi tên Tab/File/Layer (`F2`).
- **Kết quả chính**:
  1. **Protocol & Core (`editor-protocol`, `editor-core`, `editor-host`)**: Thêm `LayerMaskMode`, `LayerEditTarget`, `AddLayerWithOptions`, `AddLayerMask { mode }`, `ApplyLayerMask` (CoW `TilePixelDelta` + gỡ mask 1 bước Undo), `InvertLayerMask`, `SetLayerMaskLinked`, `MoveLayerMask` (gesture coalescing), `SetLayerEditTarget`, `LoadSelectionFromMask`, `TransferLayerMask`, `SoloLayerVisibility`, `RenameDocument`, `RenameDocumentFile`; `FillSelection`/`ClearSelectionPixels` hỗ trợ target `Mask`; `TiledMask::render_thumbnail` (`48×48` lazy) và `sample_canvas_preview_rgba` (Solo/Rubylith); chặn clip layer đáy (`cannot_clip_bottom_layer`).
  2. **CLI (`editor-cli`)**: Nối đủ 12 lệnh mới vào `photon-image-editorctl` và tự động hỗ trợ qua MCP `editor_dispatch`.
  3. **GUI (`editor-gui`)**:
     - Layers Panel chuẩn `[Eye] [Layer Thumb] [Link] [Mask Thumb] [Name] [Lock]`, viền focus `Pixels`/`Mask`, dấu `X` đỏ khi disable mask, thụt lề `↳` + gạch chân clip-base, `Shift+Click` chọn dải, `Alt+Click` mắt Solo / seam clipping / mask Solo, `Ctrl+Click` Layer/Mask thumb nạp selection, kéo-thả mask (`Alt+Drag` copy), nút `Add Mask` không xóa nhầm mask; sửa lỗi `.interact(Sense::click())` đè click widget con trong dòng Layer/Background.
     - Menu chuột phải 3 ngữ cảnh (`Layer` + `PluginContextTarget::EditorLayer`, `Mask`, `Background`), Top Bar `Layer > New ▸` / `Layer Mask ▸` / `Arrange ▸`, modal `New Layer…` (`Ctrl+Shift+N`), phím tắt `Ctrl+Shift+Alt+N`, `Ctrl+I` (đảo mask), `\` (Rubylith), `F2` (Rename Layer, auto-focus).
     - Tab Bar context menu (trên toàn bộ tab + vùng trống tab bar): `Rename Tab…` (double-click), `Rename File…`, `Copy Path`, `Close`, `Close Others`, `Close to the Right`, `Close All`, đồng bộ lên `File` menu.
     - Canvas hiển thị cached Mask Solo / Rubylith (`0` idle GPU uploads) và Move Tool di chuyển riêng mask khi Unlinked + focus Mask.
- **Kiểm chứng**: `[auto]` — `just check` **PASS 4/4** (**54 suites / 361 passed / 0 failed**), `just build editor --with-headless` + `python3 scripts/verify_phase9_editor.py` **PASS 3/3** (`sparse_16k_empty_bytes = 0`, `journal_divergences = 0`, `idle_gpu_uploads = 0`, `pan_zoom_recomposite_delta = 0`, `open_4k_ms = 33.5 ms`).

---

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
