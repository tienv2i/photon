# Development Handoff — `photon` (Photon Image Suite)

> **Điểm đồng bộ trạng thái giữa các phiên làm việc cho mọi coding agent** (OpenCode, Codex,
> Antigravity, …). Chỉ cập nhật khi trạng thái / quyết định / việc đang dở thay đổi.
> Luật phát triển: [`../AGENTS.md`](../AGENTS.md) · Hướng dẫn dev: [`../README.dev.md`](../README.dev.md).

---

## 1. Trạng thái & Git

| Mục | Giá trị (2026-12-01) |
|---|---|
| Repository | `/mnt/sdd-data/Projects/photon` (symlink `~/Projects/photon`), `origin = git@github.com:tienv2i/photon` |
| Nhánh làm việc | `main` @ `9603a72` — `feat(viewer,ui): multi-format export options, interactive crop handles, sidebar dock/scroll & Wayland startup fit` |
| Phiên bản | `0.1.7-dev` · Rust edition 2024 · MSRV 1.95 · resolver 2 |
| Nhánh khác | `origin/feat/viewer-plugin-engine` (`179af1b`, đã gộp vào `main`), `legacy` (`8422969`, mã `iced`/`wgpu` cũ), `wip-legacy` (`db98bf6`, dirty edits cũ) |
| L1/L2 | **in-repo** `crates/framework/*` + `crates/components/*`, nối bằng `path =`. `Cargo.lock` **không** tham chiếu `photon-framework` |
| Sibling repo | `~/Projects/photon-framework` tồn tại song song nhưng **không** được `photon` dùng; `.cargo/config.toml` của repo này chỉ cấu hình `clang` + `lld` |
| Working tree | Có thay đổi chưa commit: bản viết lại `README.md`, `README.dev.md`, `docs/{ARCHITECTURE,CLI,COMPONENTS,CONFIG,HANDOFF,STATE,TEST-REPORT,WALKTHROUGH}.md`, `docs/archive/walkthrough-archive.md`, `docs/plans/{technical-debt-and-remaining-work,viewer-plugin-engine-plan}.md`, `AGENTS.md`, `crates/apps/image-viewer/AGENTS.md`, và **1 fix mã nguồn**: `crates/apps/image-manager/gui/src/components/views.rs` (unused `DesignTokens` import) |

---

## 2. Việc đã hoàn thành (mốc gần nhất)

- **Bản dev build sạch**: `cargo clean` (44 131 file / 8.1 GiB) → `python3 scripts/app.py install-dev all
  --with-headless` **PASS** (7 phút 39 giây, exit 0); 9 wrapper `~/.local/bin/photon-*-dev` đã stage.
- **Kiểm thử**: `cargo test --workspace` → **283 passed / 0 failed**.
- **Cổng CI đã sửa**: `HEAD` fail `clippy -D warnings` ở `manager-gui` (unused `DesignTokens` import) —
  đã sửa tối thiểu, nay `clippy --workspace --all-targets -- -D warnings` **PASS**. `cargo fmt --check`
  vẫn đỏ do nợ có sẵn (thiếu `rust-toolchain.toml`) → ghi thành **T14**, chưa reformat.
- **Viewer**: Quick Edit + Export/Print (14 định dạng + PDF, crop handle tương tác, sidebar dock/scroll,
  Wayland startup fit), Info/Inspector tách riêng, Quick Actions 32 mục với `Spring`, cỡ icon 20–256 pt,
  OCR & Translate region plugin (Phase A–J + O).
- **Manager**: refactor hoàn chỉnh từ `image-browser`, 3 chế độ xem, `.phth` disk cache, Explorer, filter.
- **Editor**: Phase 9A–9E + clipboard + panel nhiều tab + Seamless IDE Dock.
- **L1/L2**: plugin contract (`fw-shell::{PluginRegistry, PluginProcess}`), `comp-egui-kit::{size_binding,
  size_presets, plugin_ui}`, `dialogs::clamp_dialog_rect`, `comp-image::edit` + PDF, `WindowCommandController`.
- **Tài liệu**: viết lại toàn bộ theo đúng mã nguồn (bản này + `README.md` + `README.dev.md` + `docs/*`).

---

## 3. Quyết định kiến trúc & bất biến

1. **Monorepo 3 tầng, một workspace**: L1/L2 nằm trong repo, nối bằng `path = "crates/framework/…"`.
   Giữ ranh giới `L3 → L2 → L1` một chiều để sau này tách `photon-framework` không phá vỡ gì.
   **Không** bật `[patch]` hay chuyển sang Git dependency trong lúc làm việc bình thường.
2. **Cô lập 6-crate mỗi app** (`protocol`, `core`, `host`, `headless`, `cli`, `gui`):
   - `*-{protocol,core,host,headless}`: `0%` GUI.
   - `*-cli` (`*ctl`): `0%` GUI, `0%` image decoder, `0%` `fw-runtime`/`core`/`host`/`gui`.
   - Cổng tự động: `python3 scripts/check_deps.py`.
3. **Không nhân bản L2 sang L3**: widget/helper dùng chung thuộc `crates/components/comp-*`.
4. **Cấu hình & trạng thái tách theo app + profile + instance** (`docs/CONFIG.md`); kênh dev cài
   song song qua `just install-dev`.
5. **9 luật UI** (`AGENTS.md` §4) + **spacing model theo app**: Card cho Viewer/Manager, Seamless cho Editor.
6. **Dev-first verification**: kiểm chứng hằng ngày trên bản `dev` (`target/debug`); chỉ `--release`
   khi có yêu cầu phát hành/benchmark.
7. **Session policy 2026-11-30**: agent **không tự kiểm GUI**; mọi kiểm chứng giao diện do người dùng
   làm, agent đánh dấu `[manual]` kèm lý do.

---

## 4. Nợ đang mở — xem backlog đầy đủ

Chi tiết, ước lượng và tiêu chí nghiệm thu: [`plans/technical-debt-and-remaining-work.md`](plans/technical-debt-and-remaining-work.md).

| ID | Hạng mục | Ưu tiên |
|---|---|---|
| T1 | Đóng nợ test Quick Edit / Export / Print (3 script + 4 nhóm `[manual]`) | P1 |
| T2 | Chốt `Color & Light` khi Export/Print (nướng màu vs chỉ preview) | P1 |
| T3 | Dọn dead code `EditTool::Transform` (`viewer-gui/src/components/quick_edit_panel.rs`) | P3 |
| T4 | Wayland `xdg_activation_v1` + gom `window_focus` lên L2 cho cả 3 app | P1 |
| T5 | Viewer Toolbar HUD Phase 2 (`Bottom`/`HUD`, `ToolbarConfig`, `hud_*`) | P2 |
| T6 | OCR/Translate Phase K (live preview), L (Dual/Vertical), M (định dạng khó), N (model lifecycle) | P2 |
| T7 | Editor Post-9E tools (Marquee/Crop/Brush/Eraser/Gradient/Eyedropper/Text/Shape) | P1 |
| T8 | Manager Batch & Plugins (chờ T9) | P2 |
| T9 | L1 Child Process Supervisor + Flow Control (RFC trước khi code) | P1 |
| T10 | Windows IPC (`fw_ipc::server` cho `not(unix)`) | P2 |
| T11 | Kiểm chứng GUI GNOME Shell thật + Windows native | P2 |
| T12 | Hạ tầng test: `magick`/poppler trong CI, guard kích thước cửa sổ | P3 |
| T13 | Tài liệu (đã hoàn tất trong phiên này) | ✅ |
| T14 | `cargo fmt --check` đỏ ở `HEAD` (13 file / 33 hunk, thiếu `rust-toolchain.toml`) — chặn CI | **P0** |

Đã đóng gần đây: **`editor-gui` idle `shutdown` trên X11** — watcher `host.quit_rx.changed()` gọi
`repaint_hook`, thoát trong ~110 ms trên X11.

---

## 5. Kiểm chứng chuẩn

```bash
just check                                        # dep gate + fmt + clippy -D warnings + test
```
> ⚠️ `just check` dừng ở bước `cargo fmt --check` (nợ có sẵn — **T14**). Ba bước còn lại PASS:
> `python3 scripts/check_deps.py`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

```bash
just build all --with-headless                    # 3 app, 0% crate GUI
just install-dev all --with-headless              # bản dev song song vào ~/.local
python3 scripts/verify_<vùng>.py                  # script theo vùng chạm
```

- Kết quả gần nhất: `cargo test --workspace` **283 pass / 0 fail**; `check_deps.py` PASS.
- Trên VM có cửa sổ bị WM thu nhỏ (`~529×414`), một số script GUI fail do toolbar overflow — ghi là
  giới hạn môi trường, **không** dựng workaround Xvfb.

---

## 6. Việc đang dở & câu hỏi chờ quyết định

**Đang dở**: không có thay đổi mã nguồn dở. Phiên này viết tài liệu + audit, và sửa **một** lỗi cổng CI
đã có sẵn ở `HEAD` (`manager-gui` unused import `DesignTokens` — 1 dòng import chuyển vào `mod tests`).
Chưa commit, chưa push.

**Chờ người dùng chốt**:

1. **T2** — `Color & Light` nên nướng vào tệp xuất (phương án A) hay chỉ preview kèm cảnh báo trong
   dialog Export (phương án B)?
2. **Đợt 3** — đi **(A) Editor tools**, **(B) OCR/Translate hoàn chỉnh**, hay **(C) L1 supervisor** trước?
3. **Môi trường** — mở rộng sang **Windows native** ngay (T10–T11) hay giữ **Linux-first**?
4. **Chính sách test** — tiếp tục "agent không tự kiểm GUI" hay cho phép agent chạy script GUI tự động?
5. **T14** — có muốn agent làm luôn (ghim `rust-toolchain.toml` + 1 commit `style:` reformat 13 file)
   hay để người dùng tự làm để kiểm soát diff?
