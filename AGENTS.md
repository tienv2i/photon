# AI Agent Instructions — Photon Image Suite (`0.1.7-dev`, L3 Applications)

> **Phạm vi kho mã nguồn**: Repository **`photon`** (`tienv2i/photon`) chứa bộ **3 ứng dụng sản phẩm L3** (**`photon-image-viewer`**, **`photon-image-manager`**, **`photon-image-editor`**) phụ thuộc trực tiếp vào tầng hạ tầng L1 (`fw-*`) và thư viện dùng chung L2 (`comp-*`) từ [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework) qua Cargo Git dependency. Nhánh mã nguồn cũ (`iced`/`wgpu`) được lưu trữ tại nhánh `legacy` (`wip-legacy` cho bản local trước tách).

Đọc kỹ [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), [`docs/CLI.md`](docs/CLI.md), [`docs/STATE.md`](docs/STATE.md), [`docs/WALKTHROUGH.md`](docs/WALKTHROUGH.md) và [`docs/TEST-REPORT.md`](docs/TEST-REPORT.md) trước khi chỉnh sửa mã nguồn.

## 0. Phân cấp Agent Chuyên trách theo Ứng dụng

| Ứng dụng | Quy tắc Thư mục (`AGENTS.md`) | Skill Chuyên trách (`.agents/skills/`) | KPI & Trọng tâm Bắt buộc |
|---|---|---|---|
| **Image Viewer** (`crates/apps/image-viewer/`) | [`crates/apps/image-viewer/AGENTS.md`](crates/apps/image-viewer/AGENTS.md) | `image-viewer-engineer` | Zero-Wait single-file open, `VolumeIoGate`, Filmstrip `O(visible)`, Dual/Manhwa, `.cbz/.zip/.pdf`, Tile LOD |
| **Image Manager** (`crates/apps/image-manager/`) | [`crates/apps/image-manager/AGENTS.md`](crates/apps/image-manager/AGENTS.md) | `image-manager-engineer` | `O(visible)` Grid/List/Details, QOI `.phth` disk cache, Quick Access / Explorer `/`, Viewer handoff |
| **Image Editor** (`crates/apps/image-editor/`) | [`crates/apps/image-editor/AGENTS.md`](crates/apps/image-editor/AGENTS.md) | `image-editor-engineer` | Sparse `256×256` CoW tiles, W3C blend/mask/clipping, `CompositorWorker` + `512×512` GPU tiles, `.ora`/`.psd`/safe export |

## 1. Ranh giới Kiến trúc & Quy tắc Phát triển L3

1. **Cô lập 6-Crate cho mỗi ứng dụng (`protocol`, `core`, `host`, `headless`, `cli`, `gui`)**:
   - `*-protocol`, `*-core`, `*-host`, `*-headless` tuyệt đối `0%` phụ thuộc GUI (`egui`, `eframe`, `rfd`, `comp-egui-kit`, `comp-egui-viewport`, `*-gui`).
   - `*-cli` (`*ctl`) tuyệt đối `0%` GUI, `0%` image decoder (`comp-image`, `image`, `png`...), `0%` `fw-runtime`/`*-core`/`*-host`/`*-gui`.
   - `*-protocol` không kéo `tokio` hay `fw-runtime`; mọi kiểm tra thực thi tự động qua `python3 scripts/check_deps.py`.
2. **Tái sử dụng tối đa L2 Shared Components (`photon-framework`)**:
   - Các widget/control tái sử dụng nhiều app, DPI/Font/Theme/Icons, `DialogFooterSpec`, `color_picker_dialog`, `dual_list_organizer_with_priority`, `TiledViewportPool`, `compute_scroll_zoom_factor`, `comp-image`, `comp-dir-scan`, `comp-open` nằm tại [`tienv2i/photon-framework`](https://github.com/tienv2i/photon-framework).
   - Khi cần mở rộng L2/L1 đồng thời với L3 local, bỏ comment `[patch."https://github.com/tienv2i/photon-framework.git"]` trong [`.cargo/config.toml`](.cargo/config.toml) để trỏ tới `../photon-framework`, sau đó push `photon-framework` và cập nhật `Cargo.lock` trước khi commit `photon`.
3. **Config & State cô lập từng App**:
   - Mỗi ứng dụng đọc/ghi `config.json` riêng (`~/.config/photon-image-{viewer,manager,editor}[-dev]/config.json`), tách biệt hoàn toàn với `ui_state.json`.
   - Kênh phát triển `just install-dev <app>` cài hậu tố `-dev` + `.Dev.desktop` chạy song song không ghi đè kênh Prod.

## 2. Quy trình Kiểm chứng trước khi Hoàn tất Thay đổi

Ưu tiên kiểm chứng thường nhật trên bản **`dev` (`target/debug`)**; chỉ dùng `--release` khi có yêu cầu phát hành/benchmark:
1. `just check` (`python3 scripts/check_deps.py`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`)
2. `just build viewer --with-headless && just build manager --with-headless && just build editor --with-headless`
3. Chạy các script E2E & OpenGL screenshot tương ứng với ứng dụng thay đổi:
   - `python3 scripts/verify_e2e_and_bench.py`
   - `python3 scripts/verify_phase6_ux_reader_modes.py`
   - `python3 scripts/verify_phase7_manager.py`
   - `python3 scripts/verify_phase8_containers_and_streaming.py`
   - `python3 scripts/verify_phase9_editor.py`
   - (Tuỳ chọn theo vùng chạm: `verify_phase4_open_and_formats.py`, `verify_phase5_glow_tiled_lod.py`, `bench_phase3_storage.py`)

## 3. Quy tắc Tăng Phiên bản, Tài liệu, Lưu trữ Walkthrough & Git sau mỗi Phase

1. `python3 scripts/bump_version.py` (`0.<minor>.<patch>-<stage>`, tuyệt đối không tự nhảy lên `1.0.0`) + cập nhật `Cargo.lock`.
2. Cập nhật `README.md` và `docs/{ARCHITECTURE,CLI,STATE,TEST-REPORT,WALKTHROUGH}.md`.
3. Chạy `python3 scripts/archive_walkthrough.py` để giữ `docs/WALKTHROUGH.md` gọn nhẹ.
4. Commit & push `main` lên `origin` sau khi kiểm thử pass.

## 4. Luật Thiết kế Giao diện Dùng Chung (`comp-egui-kit` — Bắt buộc)

1. **Segmented Control `[op1 | op2 | op3]` (`segmented_control`)**: Chỉ dùng cho `2–3` tuỳ chọn rời rạc ngang cấp.
2. **Ưu tiên Dropdown (`ComboBox`)**: Cho tập `>= 4` mục hoặc có `Custom…`.
3. **Bố cục Settings Grid 2 cột & Canh phải đồng đều**: `setting_row`, `setting_toggle_row`, `setting_dimensions_row`, `preset_color_dropdown`, `labeled_scrubber` thẳng một mép phải chung; không animate resize dialog khi chuyển tab.
4. **Color Option Dropdown + Color Picker**: 1 Dropdown duy nhất (không swatch rời bên ngoài), chọn `Custom…` mở `color_picker_dialog` -> hiển thị `Custom #RRGGBB`.
5. **Quick Actions Dual-List**: Dùng `dual_list_organizer` / `dual_list_organizer_with_priority` (`Add >`/`< Remove` + `Up`/`Down` + `Pin`/`PinOff`).
6. **Modal Layering & Dialog Resize**: Backdrop `Order::Middle` dưới Dialog `Order::Foreground`; modal cấp 2 `Order::Tooltip`; resize dialog chỉ qua góc dưới bên phải.
7. **Toggle Popover / Menu (`popup_menu_with_options`)**: Truyền `trigger_rect` (nhấn 1 mở, nhấn 2 đóng), dùng `trailing_check: true` + `stay_open_ids` cho các mục toggle trực tiếp.
8. **Dialog Footer & Deferred Staged Draft (`DialogFooterSpec`)**: Mặc định cho dialog cấu hình dùng `DialogFooterSpec::restore_ok_cancel_apply` (`Restore Default` trái `---` `OK` | `Cancel` | `Apply` phải), mọi widget chỉ cập nhật `draft` cho tới khi bấm `Apply` hoặc `OK`.
