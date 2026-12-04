# AI Agent Instructions — Photon Image Suite (`0.1.8-dev`, L1 + L2 + L3 Monorepo)

> **Entry point chung cho mọi coding agent** (Antigravity, OpenCode, Codex, v.v.).
> **Phạm vi kho mã nguồn**: Repository **`photon`** (`tienv2i/photon`) chứa đầy đủ cả 3 tầng kiến trúc trong cùng một workspace và một nhánh `main`: **L1** (`crates/framework/fw-*`), **L2** (`crates/components/comp-*`), và **L3** (`crates/apps/{image-viewer,image-manager,image-editor}`). Ranh giới phụ thuộc giữa 3 tầng vẫn được giữ nghiêm ngặt để có thể tách `photon-framework` ra repo riêng sau này khi hoàn chỉnh. Nhánh mã nguồn cũ (`iced`/`wgpu`) được bảo toàn tại nhánh `legacy` (`wip-legacy` cho bản local trước tách).

## 0. Progressive Disclosure (Tiết kiệm Token & Context)

1. **Luôn đọc khi bắt đầu phiên**: `AGENTS.md` (tệp này) + [`docs/HANDOFF.md`](docs/HANDOFF.md).
2. **Đọc theo phạm vi ứng dụng sửa mã**:
   - **Image Viewer** (`crates/apps/image-viewer/`): [`crates/apps/image-viewer/AGENTS.md`](crates/apps/image-viewer/AGENTS.md) + `.agents/skills/image-viewer-engineer/SKILL.md`
   - **Image Manager** (`crates/apps/image-manager/`): [`crates/apps/image-manager/AGENTS.md`](crates/apps/image-manager/AGENTS.md) + `.agents/skills/image-manager-engineer/SKILL.md`
   - **Image Editor** (`crates/apps/image-editor/`): [`crates/apps/image-editor/AGENTS.md`](crates/apps/image-editor/AGENTS.md) + `.agents/skills/image-editor-engineer/SKILL.md`
3. **Chỉ đọc tài liệu sâu khi task yêu cầu**:
   - Kiến trúc, I/O & `install-dev`: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
   - Lệnh CLI (`*ctl`) & MCP tools: [`docs/CLI.md`](docs/CLI.md)
   - Cấu hình, đường dẫn, biến môi trường: [`docs/CONFIG.md`](docs/CONFIG.md)
   - Lệnh wrapper, automation, quy trình kiểm chứng: [`README.dev.md`](README.dev.md)
   - Kế hoạch / backlog: [`docs/plans/technical-debt-and-remaining-work.md`](docs/plans/technical-debt-and-remaining-work.md) (các kế hoạch đã hoàn tất lưu tại `docs/archive/plans/`)
   - Lịch sử / trạng thái / benchmark: [`docs/STATE.md`](docs/STATE.md), [`docs/TEST-REPORT.md`](docs/TEST-REPORT.md), [`docs/WALKTHROUGH.md`](docs/WALKTHROUGH.md)
   - API L2 shared components: [`docs/COMPONENTS.md`](docs/COMPONENTS.md)
   - Quy tắc L1/L2: [`crates/framework/AGENTS.md`](crates/framework/AGENTS.md), [`crates/components/AGENTS.md`](crates/components/AGENTS.md)

## Application-Driven Parallel Development (Single Repo, 3 Layers)

- L1 (`crates/framework`), L2 (`crates/components`), và L3 (`crates/apps`) được phát triển song song trong cùng một repository và một nhánh `main` (không co-dev qua 2 repo hay Cargo `[patch]`).
- Ưu tiên hoàn thiện tính năng, UX/UI và workflow thực tế tại tầng ứng dụng L3.
- Framework L1/L2 được mở rộng theo nhu cầu thực tế của ứng dụng.
- Không trì hoãn tính năng ứng dụng chỉ để hoàn thiện framework mang tính giả định.
- Không trừu tượng hóa quá sớm hoặc tạo abstraction không có nhu cầu rõ ràng.
- Giữ nghiêm ranh giới trách nhiệm và hướng phụ thuộc một chiều `L3 -> L2 -> L1` (L1 không phụ thuộc L2/L3; L2 không phụ thuộc L3) để sau này tách `photon-framework` ra đơn giản.
- Bảo toàn Automation-First, CLI, Headless, MCP, Journal và Replay.
- Mọi thay đổi L1/L2 phải có kiểm thử và không gây hồi quy cho các ứng dụng L3 hiện có.
- Cập nhật tài liệu và trạng thái triển khai theo bằng chứng kiểm thử thực tế.

## 1. Ranh giới Kiến trúc & Quy tắc Phát triển L3

1. **Cô lập 6-Crate cho mỗi ứng dụng (`protocol`, `core`, `host`, `headless`, `cli`, `gui`)**:
   - `*-protocol`, `*-core`, `*-host`, `*-headless` tuyệt đối `0%` phụ thuộc GUI (`egui`, `eframe`, `rfd`, `comp-egui-kit`, `comp-egui-viewport`, `*-gui`).
   - `*-cli` (`*ctl`) tuyệt đối `0%` GUI, `0%` image decoder (`comp-image`, `image`, `png`...), `0%` `fw-runtime`/`*-core`/`*-host`/`*-gui`.
   - `*-protocol` không kéo `tokio` hay `fw-runtime`; mọi kiểm tra thực thi tự động qua `python3 scripts/check_deps.py`.
2. **Tái sử dụng tối đa L2 Shared Components (`crates/components/`)**:
   - Widget dùng chung nhiều app, DPI/Font/Theme/Icons, `DialogFooterSpec`, `color_picker_dialog`, `dual_list_organizer_with_priority`, `empty_state`, `TiledViewportPool`, `compute_scroll_zoom_factor`, `comp-image`, `comp-dir-scan`, `comp-open` nằm tại `crates/components/`. Không nhân bản logic L2 sang L3.
3. **Config & State cô lập từng App**:
   - Mỗi ứng dụng đọc/ghi `config.json` riêng (`~/.config/photon-image-{viewer,manager,editor}[-dev]/config.json`), tách biệt với `ui_state.json`.
   - Kênh phát triển `just install-dev <app>` cài hậu tố `-dev` + `.Dev.desktop` chạy song song không ghi đè kênh Prod.

## 2. Kiểm chứng theo nhu cầu (không bắt buộc cho mọi commit)

**Quy tắc chính: chỉ test/check khi thực sự cần thiết.** Commit thường ngày (docs, scripts, UI tinh chỉnh, đổi tên) **không** phải chạy full `just check` + toàn bộ E2E script.

- **Không cần chạy** `just check` / E2E khi: chỉ sửa docs/README/plans, commit trung gian, hoặc thay đổi cục bộ đã biết rõ phạm vi.
- **Nên chạy kiểm chứng hẹp**: `cargo check -p <crate bị chạm>` hoặc `cargo test -p <crate>` cho crate đã sửa.
- **Chạy đầy đủ** `just check` + script verify tương ứng chỉ khi: chạm ranh giới crate/dependency (`check_deps.py`), thay đổi protocol/persisted config, trước khi phát hành/benchmark, hoặc khi người dùng yêu cầu rõ.
- Khi bỏ qua, ghi trong commit/PR là "chưa chạy full verification + lý do" thay vì tuyên bố đã kiểm chứng.

Khi chạy kiểm chứng đầy đủ, ưu tiên bản **`dev` (`target/debug`)**; chỉ dùng `--release` khi có yêu cầu phát hành/benchmark:
1. `just check` (`scripts/check_deps.py`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`) — toàn bộ 4 cổng phải PASS (`rust-toolchain.toml` & `rustfmt.toml` đã ghim tại root).
2. `just build viewer --with-headless && just build manager --with-headless && just build editor --with-headless`
3. Chạy các script E2E & OpenGL screenshot tương ứng với vùng thay đổi:
   - `python3 scripts/verify_e2e_and_bench.py`
   - `python3 scripts/verify_phase6_ux_reader_modes.py`
   - `python3 scripts/verify_phase7_manager.py`
   - `python3 scripts/verify_phase8_containers_and_streaming.py`
   - `python3 scripts/verify_phase9_editor.py`
   - (Tuỳ chọn theo vùng chạm: `verify_phase4_open_and_formats.py`, `verify_phase5_glow_tiled_lod.py`, `verify_viewer_ocr_translate.py`, `verify_viewer_quick_edit_export.py`, `bench_phase3_storage.py`)

### 2.1 Thao tác Đặc biệt — Dừng và Nhờ Người dùng

- **Agent tự làm**: build / test / clippy / script verify / screenshot / `ui-tree` / `debug resize` (với kích thước `>= min_inner_size` trên cửa sổ floating/maximized/fullscreen) / `debug wake-up` / `debug restore`.
- **Phải dừng và nhờ người dùng**: thao tác kéo thả/gỡ tile cứng trên WM khi compositor từ chối resize, test dưới `min_inner_size` nếu không dùng cờ debug, đổi theme desktop trên WM, đổi resolution, sửa config người dùng, hoặc thao tác cần quyền root — nêu "cần gì – vì sao – cách làm – tiêu chí kiểm chứng", rồi chờ.
- Không dựng workaround (Xvfb, DBus/WM script, `kwinrulesrc`, vá config người dùng) để đủ checklist; ghi `[manual]` + "chưa kiểm chứng + lý do" thay vì tuyên bố đạt.

## 3. Versioning, Docs & Git sau mỗi Phase

1. `python3 scripts/bump_version.py` (`0.<minor>.<patch>-<stage>`, không nhảy lên `1.0.0`) + đồng bộ `Cargo.lock`.
2. Cập nhật `README.md`, `README.dev.md` và `docs/{ARCHITECTURE,CLI,CONFIG,COMPONENTS,STATE,TEST-REPORT,WALKTHROUGH,HANDOFF}.md`.
3. Chạy `python3 scripts/archive_walkthrough.py`.
4. Commit & push `main` lên `origin`; chỉ chặn push khi cổng kiểm chứng **đã chạy** và fail (xem §2 về việc lược bỏ test không cần thiết).

## 4. Luật Thiết kế Giao diện Dùng Chung (`comp-egui-kit` — Bắt buộc)

1. **Segmented Control `[op1 | op2 | op3]` (`segmented_control`)**: Liền khối có `border_strong` + separator dọc; chỉ dùng cho `2–3` tuỳ chọn ngang cấp.
2. **Dropdown (`ComboBox`)**: Cho tập `>= 4` mục hoặc có `Custom…`.
3. **Settings Grid 2 cột & Canh phải đồng đều**: `setting_row`, `setting_toggle_row`, `setting_dimensions_row`, `preset_color_dropdown`, `labeled_scrubber` thẳng một mép phải chung; không animate resize dialog khi đổi tab.
4. **Color Dropdown + Picker**: 1 Dropdown duy nhất (không swatch rời bên ngoài), `Custom…` mở `color_picker_dialog` -> hiển thị `Custom #RRGGBB`.
5. **Quick Actions Dual-List**: `dual_list_organizer` / `dual_list_organizer_with_priority` (`Add >`/`< Remove` + `Up`/`Down` + `Pin`/`PinOff`).
6. **Modal Layering & Resize**: Backdrop `Order::Middle` dưới Dialog `Order::Foreground`; modal cấp 2 `Order::Tooltip`; resize dialog chỉ qua góc dưới phải.
7. **Toggle Popover (`popup_menu_with_options`)**: Truyền `trigger_rect` (nhấn 1 mở, nhấn 2 đóng), dùng `trailing_check: true`; các menu Options/Settings/Popover ở cả 3 app thống nhất `stay_open_ids: &[]` để tự động đóng menu ngay sau khi chọn tính năng.
8. **Dialog Footer & Deferred Staged Draft (`DialogFooterSpec`)**: Mặc định dialog cấu hình dùng `DialogFooterSpec::restore_ok_cancel_apply` (`Restore Default` trái `---` `OK` | `Cancel` | `Apply` phải); mọi widget chỉ cập nhật `draft` cho tới khi bấm `Apply` hoặc `OK`.
9. **Spacing & Border Model theo app & Quy ước Màu sắc 3 Tầng**: **Card/Dashboard** cho Viewer & Manager, **Seamless IDE Dock** cho Editor. Không dùng chung một bộ luật spacing cho cả 3 app; đọc chi tiết trong `crates/apps/image-{viewer,manager,editor}/AGENTS.md`, primitive/style do `comp-egui-kit::sidebar` ở `crates/components/comp-egui-kit` sở hữu. Border không thay thế gap/padding. Chỉ khối chức năng (cards, toolbars, status bar, dialogs) dùng `bg_surface`/`bg_elevated`; các phần wrapper và sidebar ở `CardTransparent` không tô nền riêng mà trùng nền ứng dụng `bg_app`; `bg_canvas` chỉ dành cho viewport ảnh/canvas và thumbnail wells.
10. **Định danh & Chiều cao Ổn định cho Multi-Mode Dialog**: Cấm dùng chuỗi thay đổi theo tab/mode làm `title` định danh `win_id` của `modal_dialog*` (phải tách `id_salt` cố định khỏi `title`). Mọi dialog nhiều mode hoặc có số hàng đổi theo lựa chọn (như Export/Print) giữ chiều cao ổn định (`fixed_height` hoặc tab container) thay vì `auto_sized()` nhảy kích thước liên tục.
11. **Chuẩn `Esc` / `Enter` & Không Early-Return trong Dialog Body**: Mọi blocking modal (`modal_dialog`, `modal_dialog_with_footer`, `settings_dialog`) hỗ trợ `Key::Escape` đóng đúng thứ tự layering (`Order::Tooltip` đóng trước `Order::Foreground`). Cấm `return` sớm giữa closure render body làm chớp mất nửa dưới dialog khi đổi trạng thái.
12. **Đồng bộ `enabled` Footer & Capability Honesty**: Mọi `DialogFooterButton` có điều kiện xác nhận bắt buộc gọi `.with_enabled(can_confirm)` khớp 100% với `SemanticNode::enabled` trong `ui-tree`. Không bật mặc định hoặc cho thao tác control khi backend chưa nối thực thi.
13. **Hình học `setting_row`, Cô lập State theo Mode & Semantic Rect thật**: Không dùng `ui.checkbox(...)` rời trong dialog cấu hình/tác vụ; không đặt text cảnh báo nhiều dòng vào cột phải `ctrl_w` cố định cao `28.0 pt` của `setting_row` (dùng `status_banner` / block riêng); dùng `truncated_label` + `format_bytes` cho dòng tóm tắt path/dung lượng; không hardcode `26.0` thay `DesignTokens::CONTROL_HEIGHT` hay `.min(180.0)` làm gãy mép phải; tách state nháp theo từng mode; và L2 dialog shell (`settings_dialog`, `modal_dialog_with_footer`) trả về `dialog_rect: Option<Rect>` từ `area_rect(win_id)` làm nguồn sự thật cho `ui-tree`.
14. **Giao diện Tinh gọn — Không Giải thích/Chú thích thừa**: Không đưa đoạn văn giải thích, hướng dẫn sử dụng hay chú thích mô tả dài dòng vào giao diện chính của ứng dụng (panel, toolbar, settings, dialog); ưu tiên nhãn ngắn gọn, tự giải thích, tooltip khi cần, và bố cục sạch sẽ tối giản.
15. **Dialog Tự động Bung đủ Chiều cao (`auto_fit_height`)**: Mọi dialog (`modal_dialog`, `modal_dialog_with_footer_opts`, `settings_dialog`) mặc định phải tự động bung đủ chiều cao theo nội dung khi vừa mở ra (và khi đổi nội dung/tab) để **không bị thanh cuộn (`ScrollArea`)** nếu màn hình/viewport còn đủ không gian; chỉ kích hoạt scroll khi chiều cao nội dung thực sự vượt quá chiều cao tối đa khả dụng của cửa sổ.
16. **Dialog Tinh chỉnh / Bộ lọc của Editor (`transparent_backdrop` + `Live Preview`)**: Các dialog tinh chỉnh thông số, kích thước, màu sắc, ánh sáng hoặc bộ lọc trên Photon Editor (như `Image Size`, `Canvas Size`, `Adjustments`, `Filter`) phải:
    - Mở dạng modal với **canvas không bị làm mờ** (`ModalDialogOptions { transparent_backdrop: true, auto_fit_height: true, fixed_height: None, .. }`) nhưng vẫn chặn tương tác nền ngoài dialog.
    - Đặt nút toggle **`Live Preview`** (mặc định bật `true`, `Icon::Eye`/`Icon::EyeOff`, `.with_selected(live_preview)`) ở **bên trái cùng hàng** với **`Apply | Cancel`** ở **bên phải** qua `DialogFooterSpec::custom(vec![live_preview_btn], vec![apply_btn, cancel_btn])`.
    - Hỗ trợ xem trước và áp dụng đúng theo **Selection** (`SelectionMask`, giữ nguyên vùng ngoài selection) và **Layer / Target** đang chọn (`Pixels` vs `Mask`, chặn khi `locked`); chỉ ghi 1 bước Undo khi bấm `Apply`, huỷ qua `Cancel`/`Esc` hoặc tắt `Live Preview` trả về `0` thay đổi.
