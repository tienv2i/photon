# Development Handoff — `photon` (Photon Image Suite)

> **Điểm đồng bộ trạng thái giữa các phiên làm việc cho mọi coding agent** (OpenCode, Codex,
> Antigravity, …). Chỉ cập nhật khi trạng thái / quyết định / việc đang dở thay đổi.
> Luật phát triển: [`../AGENTS.md`](../AGENTS.md) · Hướng dẫn dev: [`../README.dev.md`](../README.dev.md).

---

## 1. Trạng thái & Git

| Mục | Giá trị (2026-12-01) |
|---|---|
| Repository | `/mnt/sdd-data/Projects/photon` (symlink `~/Projects/photon`), `origin = git@github.com:tienv2i/photon` |
| Nhánh làm việc | `main` @ `ac1736a` — `docs: rewrite README + docs set, add CONFIG & tech-debt backlog` |
| Phiên bản | `0.1.7-dev` · Rust edition 2024 · MSRV 1.95 · resolver 2 |
| Nhánh khác | `origin/feat/viewer-plugin-engine` (`179af1b`, đã gộp vào `main`), `legacy` (`8422969`, mã `iced`/`wgpu` cũ), `wip-legacy` (`db98bf6`, dirty edits cũ) |
| L1/L2 | **in-repo** `crates/framework/*` + `crates/components/*`, nối bằng `path =`. `Cargo.lock` **không** tham chiếu `photon-framework` |
| Sibling repo | `~/Projects/photon-framework` tồn tại song song nhưng **không** được `photon` dùng; `.cargo/config.toml` của repo này chỉ cấu hình `clang` + `lld` |
| Working tree | Đang triển khai Đợt 0 (dọn plan cũ sang `docs/archive/plans/`, hợp nhất `T15–T21`, T14 toolchain/fmt) |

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
5. **13 luật UI** (`AGENTS.md` §4) + **spacing model theo app**: Card cho Viewer/Manager, Seamless cho Editor.
6. **Dev-first verification**: kiểm chứng hằng ngày trên bản `dev` (`target/debug`); chỉ `--release`
   khi có yêu cầu phát hành/benchmark.
7. **Kiểm chứng GUI**: phiên 2026-12-01 được phép chạy `verify_*.py` tự động; các bước đòi hỏi thao tác WM/OS thật ngoài script vẫn ghi `[manual]`.
8. **Document & Spec sync (`T21`)**: sau mỗi đợt hoàn tất phải cập nhật lại tài liệu & đặc tả (`docs/*`, `AGENTS.md`).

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
| T13 | Tài liệu đợt đầu (đã hoàn tất 2026-12-01) | ✅ |
| T14 | `cargo fmt --check` đỏ ở `HEAD` (13 file / 33 hunk, thiếu `rust-toolchain.toml`) — chặn CI | **P0** |
| T15 | Sửa co giãn `comp-egui-kit::dialogs` + `SizeBinding` + chuẩn hoá `export_dialog.rs` | P1 |
| T16 | Phím tắt 3 app + `CropDraft`/`crop_xy_row` + Manhwa `Ctrl + Scroll` zoom | P1 |
| T17 | Sửa lỗi & tinh gọn UI OCR & Translate (`region_panel.rs` + floating + `plugin_ui.rs`) | P1 |
| T18 | `Apply`/`Reset` Light & Color (`color_panel.rs`) + `save_edited_in_place` (nối T2) | P1 |
| T19 | Đồng bộ Settings 3 app + Quick Actions (`Print`, `Spring`, `Pin`, `Fill`, `To Top/Bottom`) | P2 |
| T20 | Promote dùng chung L2/L1 (`CommonUiPrefs`, `VolumeIoGate`, `ThumbKey`, `fw-protocol/storage/cli`) | P2 |
| T21 | Cập nhật lại toàn bộ Document & Spec sau từng đợt | **P1** |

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

## 6. Việc đang dở & Quyết định đã chốt (2026-12-01)

**Đang thực hiện**: Đợt 0 (lưu trữ 7 plan cũ sang `docs/archive/plans/`, hợp nhất `T15–T21`, triển khai `T14`) → Đợt 1 (`T15`, `T4`, `T19`, `T18+T2`, `T17`, `T16`, `T3`, `T1`, `T12`).

**Đã chốt với người dùng**:
1. Plan cũ trong `docs/plans/` → **chuyển sang `docs/archive/plans/`**.
2. **T14 + Quy tắc UI 10–13 + đồng bộ Settings 3 app** → làm hết.
3. **T2 + T18** → **nướng màu** `Color & Light` qua `Apply` + `Export`.
4. **Thứ tự Đợt 3** → agent tự chọn hợp lý (`T7` Editor tools → `T6` OCR K–N → `T9` L1 Supervisor → `T8` Manager Batch).
5. **Kiểm chứng GUI** → **cho phép agent chạy `verify_*.py`** trong phiên này; luôn nhớ cập nhật lại document & spec (`T21`).
