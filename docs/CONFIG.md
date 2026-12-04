# Cấu hình, Trạng thái & Dữ liệu người dùng (`CONFIG.md`)

> Áp dụng cho **Photon Viewer / Manager / Editor** phiên bản **`0.1.9-dev`**.
> Mọi giá trị mặc định, khóa JSON và khoảng hợp lệ dưới đây được đọc **trực tiếp từ mã nguồn**
> (`crates/apps/*/protocol/src/config.rs`) và đối chiếu với `*ctl config show` chạy trên bản `dev`
> build từ `main` @ `eefe01e` (2026-12-01).

---

## 1. Nguyên tắc: cách ly theo `(app, profile, instance)`

Mỗi ứng dụng tách dữ liệu theo **3 chiều độc lập**:

| Chiều | Giá trị | Ảnh hưởng |
|---|---|---|
| **app** | `photon-image-viewer` · `photon-image-manager` · `photon-image-editor` | tên thư mục dữ liệu |
| **profile** | `prod` · `dev` · `sandbox` | hậu tố `-dev`, thư mục sandbox, app id, socket, icon taskbar |
| **instance** | `default`, `win-2`, `<id>` | thư mục con `instances/<id>`, socket riêng |

Nhờ vậy bản Prod và bản Dev chạy **cùng lúc** mà không tranh socket, không ghi đè config, không
lẫn log.

### 1.1 Profile mặc định

| Build | Profile mặc định khi không truyền `--profile` |
|---|---|
| `cargo build` (debug) | `dev` |
| `cargo build --release` | `prod` |

Thứ tự ưu tiên: cờ `--profile` > biến `PHOTON_<APP>_PROFILE` > mặc định theo build.

```bash
photon-image-viewer                      # debug build -> profile dev
photon-image-viewer --profile prod       # ép profile prod trên bản debug
PHOTON_VIEWER_PROFILE=prod photon-image-viewer
```

Wrapper `-dev` (do `just install-dev` tạo) tự đặt `PHOTON_<APP>_PROFILE=dev`:

```sh
#!/bin/sh
export PHOTON_VIEWER_PROFILE="${PHOTON_VIEWER_PROFILE:-dev}"
exec "/…/photon/target/debug/photon-image-viewer" "$@"
```

---

## 2. Đường dẫn dữ liệu

Ví dụ với **viewer**, profile **dev**, instance **default**. Thay `photon-image-viewer` bằng
`photon-image-manager` / `photon-image-editor` cho 2 app còn lại (bỏ `-dev` nếu dùng profile prod).

| Loại | Đường dẫn |
|---|---|
| Config dùng chung của app | `~/.config/photon-image-viewer-dev/config.json` |
| Config riêng của instance (ưu tiên khi tồn tại) | `~/.config/photon-image-viewer-dev/instances/default/config.json` |
| Trạng thái UI | `~/.local/state/photon-image-viewer-dev/instances/default/ui_state.json` |
| Log | `~/.local/state/photon-image-viewer-dev/instances/default/logs/` |
| Journal lệnh (JSONL) | `~/.local/state/photon-image-viewer-dev/instances/default/journal/commands.jsonl` |
| Ảnh chụp debug | `~/.local/state/photon-image-viewer-dev/instances/default/screenshots/` |
| Danh sách mở gần đây | `~/.local/state/photon-image-viewer-dev/recent.json` |
| Cache thumbnail (`.phth`), snapshot plugin | `~/.cache/photon-image-viewer-dev/instances/default/` |
| Socket IPC | `$XDG_RUNTIME_DIR/photon-image-viewer-dev/instances/default/control.sock` (nếu đường dẫn > 100 byte → `$TMPDIR/fw-<hash>.sock`) |
| Thư mục plugin (chỉ Viewer) | `$PHOTON_PLUGIN_DIRS` → `~/.local/share/photon-dev/plugins` → `~/.local/share/photon/plugins` |

Gốc các thư mục tuân theo XDG:

| Biến | Mặc định |
|---|---|
| `XDG_CONFIG_HOME` | `~/.config` |
| `XDG_STATE_HOME` | `~/.local/state` |
| `XDG_CACHE_HOME` | `~/.cache` |
| `XDG_DATA_HOME` | `~/.local/share` |
| `XDG_RUNTIME_DIR` | fallback `$TMPDIR` (socket có thể bị băm thành tên ngắn) |

### 2.1 Cây thư mục sandbox

`--sandbox-dir /tmp/sb` gom **tất cả** dữ liệu vào một cây duy nhất, không chạm `$HOME` — dùng
cho CI và script:

```text
/tmp/sb/photon-image-viewer-sandbox/
├── config/{config.json, instances/default/config.json}
├── state/instances/default/{ui_state.json, logs/, journal/, screenshots/}
├── cache/instances/default/
├── data/
└── run/instances/default/control.sock
```

Bỏ `--sandbox-dir` khi chọn profile `sandbox` thì hệ thống tự dùng
`$TMPDIR/photon-image-viewer-sandbox-<user>`.

### 2.2 Xem đường dẫn thực tế

```bash
photon-image-viewerctl-dev --pretty config path
```

Trả về JSON gồm `profile`, `app_id`, `instance_id`, `active_config_file`,
`shared_app_config_file`, `instance_config_file`, `ui_state_file`.

---

## 3. `config.json`

```bash
photon-image-viewerctl-dev config show                # in config đã sanitize (JSON một dòng)
photon-image-viewerctl-dev --pretty config show       # JSON nhiều dòng (--pretty là cờ TOÀN CỤC)
photon-image-viewerctl-dev config init                # ghi config mặc định (--force để ghi đè)
photon-image-viewerctl-dev config validate            # kiểm tra bound, in lỗi nếu có
```

> `--pretty` là cờ **toàn cục** của `*ctl`, phải đặt **trước** subcommand
> (`--pretty config show`), không phải sau (`config show --pretty` sẽ báo lỗi).

Mọi config đọc từ đĩa đều đi qua `sanitized()` trước khi dùng: giá trị ngoài khoảng bị **clamp**
chứ không crash, và trường `version`/`config_version` được ghi lại theo hằng số hiện tại.

### 3.1 Viewer — `ViewerConfig` (`version: 1`)

| Nhóm | Khóa JSON | Mặc định | Khoảng hợp lệ |
|---|---|---|---|
| `decode` | `max_file_bytes` | `268435456` (256 MiB) | 64 KiB – 1 GiB |
| | `max_dimension` | `32768` | 16 – 65536 |
| | `max_pixels` | `300000000` | 256 – 536 870 912 |
| | `ram_budget_mib` | `512` | 32 – 4096 |
| | `auto_orient_exif` | `true` | — |
| `io` | `mode` | `auto` | `auto` · `fast` · `conservative` · `manual` |
| | `prefetch_enabled` | `true` | — |
| | `manual_bg_concurrency` | `2` | 1 – 4 |
| `cache` | `thumbnail_ram_mib` | `32` | 4 – 512 |
| | `thumbnail_gpu_mib` | `32` | 4 – 512 |
| | `gpu_single_tex_max_edge` | `4096` | 1024 – 16384 |
| | `gpu_tile_budget_mib` | `96` | 16 – 512 |
| `filmstrip` | `default_visible` | `false` | — |
| | `overlay` | `false` | — |
| | `tile_height_pt` | `96` | 64 – 180 |
| `appearance` | `theme_mode` | `dark` | `dark` · `light` · `system` |
| | `ui_scale_pct` / `font_scale_pct` | `100` / `100` | 75 – 200 |
| | `font_choice` | `builtin_noto` | `builtin_noto` · `system_ui` · `builtin_sans` · `cantarell` · `noto_sans` · `segoe_ui` · `dejavu_sans` · `monospace` |
| | `custom_font_path` / `custom_mono_font_path` | `null` | — |
| | `viewport_bg` | `theme_default` | `theme_default` · `checkerboard` · `black` · `dark_gray` · `neutral_gray` · `light_gray` · `white` · `custom` |
| | `viewport_custom_rgb` | `[18, 20, 24]` | — |
| | `use_svg_icons` | `false` | — |
| | `toolbar_icon_size` | `24` | số nguyên 20 – 256 pt (preset cũ `compact`/`default`/`large`/`x_large` → 20/24/28/32) |
| | `toolbar.placement` | `top` | `top` · `bottom` · `hud` |
| | `toolbar.hud_anchor` | `top_center` | `top_center` · `top_left` · `top_right` · `bottom_center` · `bottom_left` · `bottom_right` |
| | `toolbar.hud_visibility` | `auto_hide` | `auto_hide` · `always` |
| | `toolbar.hud_auto_hide_ms` | `900` | 300 – 5000 ms |
| | `toolbar.hud_show_info_chip` | `false` | `true` · `false` |
| | `hardware_acceleration` | `true` | — |
| | `anti_aliasing` | `smooth` | `off` · `smooth` · `high_quality` |
| `window` | `instance_mode` | `multi_window` | `multi_window` · `single_window_reuse` |
| | `startup_fit` | `auto_fit` | `auto_fit` · `remember_last_size` · `fixed_size` |
| | `startup_open` | `immediate` | `immediate` · `decode_first` |
| | `max_screen_pct` | `85` | 50 – 96 |
| | `min_width_pt` / `min_height_pt` | `460` / `360` | 380–1920 / 300–1440 |
| | `fixed_width_pt` / `fixed_height_pt` | `960` / `640` | ≥ min … 7680 / 4320 |
| | `remember_ui_state` | `true` | — |
| `reader` | `default_view_mode` | `single` | `single` · `dual` · `vertical` |
| | `manga_rtl` | `true` | — |
| | `manga_cover_separate` | `true` | — |
| | `manga_page_gap_pt` | `8` | 0 – 64 |
| | `manhwa_fit_mode` | `auto` | `auto` · `width` · `original` |
| `quick_actions` | `active` | 19 mục mặc định (xem §3.4) | phần tử ∈ `ExtensibleQuickActionId<ViewerQuickActionId>` (gồm slot plugin `"plugin:<plugin_id>:<contrib_id>"`) |
| | `pinned` | `["nav_group","quick_edit","edit","back_to_manager"]` | — |
| `apps` | `manager.mode`, `editor.mode` | `photon_built_in` | `photon_built_in` · `system_default` · `custom`; mỗi mục có `custom_command` (chỉ dùng khi `custom`) |

> **Cấu hình plugin (tách khỏi `ViewerConfig`)**: `ViewerConfig` không còn nhánh `region` chuyên biệt cho OCR/Translate. Danh sách plugin bật/tắt và tham số riêng của từng plugin (`mode`, `source_language`, `target_language`, `ocr_model`, `show_ocr_overlay`, v.v.) do `fw-shell` lưu trong `plugins_state.json` theo app; danh sách panel plugin đang mở lưu trong `ViewerUiState::open_plugin_panels` (`ui_state.json`).

### 3.2 Manager — `ManagerConfig` (`config_version: 1`)

| Nhóm | Khóa JSON | Mặc định | Khoảng clamp |
|---|---|---|---|
| `appearance` | `theme` | `"dark"` | `dark` · `light` · `system` |
| | `ui_scale_pct` / `font_scale_pct` | `100` / `100` | 75 – 200 |
| | `font_choice` | `"builtin_noto_sans"` | `builtin_noto_sans` · `system_default` · `custom_file` |
| | `custom_font_path` | `null` | — |
| | `use_svg_icons` / `hardware_acceleration` | `false` / `true` | — |
| | `anti_aliasing` | `"smooth"` | `off` · `smooth` · `high_quality` |
| `manager` | `default_view_mode` | `"grid"` | `grid` · `list` · `details` |
| | `default_thumb_size` | `"m"` | `xs` · `s` · `m` · `l` · `xl` |
| | `default_sort_field` / `default_sort_order` | `"name"` / `"asc"` | — |
| | `show_hidden` | `false` | — |
| | `startup_folder_mode` | `"last_folder"` | `last_folder` · `custom_folder` · `default_pictures` |
| | `custom_startup_folder` / `last_folder` | `null` | — |
| | `remember_ui_state` / `remember_last_folder` | `true` / `true` | — |
| | `left_sidebar_width` / `right_sidebar_width` | `268` / `280` | 170 – 520 / 210 – 560 |
| | `min_width_pt` / `min_height_pt` | `640` / `440` | 480 – 1920 / 360 – 1440 |
| | `window_width` / `window_height` | `1280` / `840` | ≥ min … 4096 |
| | `favorites` | `~/Pictures`, `~/Downloads`, `~/Desktop`, `~` | — |
| `cache` | `thumb_ram_budget_mib` / `thumb_gpu_budget_mib` / `thumb_disk_budget_mib` | `64` / `64` / `256` | 16–1024 / 16–1024 / 16–4096 |
| | `io_mode` | `"auto"` | `auto` · `fast` · `conservative` · `manual` |
| | `worker_threads` | `2` | 1 – 8 |
| `quick_actions` | `active` | `open_folder, copy, paste, rename, trash, refresh` | danh sách id hợp lệ |
| `apps` | `viewer.mode` / `editor.mode` / `manager.mode` | `photon_built_in` / `photon_built_in` / `system_default` | `photon_built_in` · `system_default` · `custom` |

### 3.3 Editor — `EditorConfig` (`version: 1`)

| Nhóm | Khóa JSON | Mặc định | Khoảng clamp |
|---|---|---|---|
| `appearance` | `theme` | `"dark"` | `dark` · `light` · `system` |
| | `ui_scale_pct` / `font_scale_pct` | `100` / `100` | 75 – 200 |
| | `font_choice` | `"builtin_noto_sans"` | `builtin_noto_sans` · `system_default` · `custom_file` |
| | `custom_font_path` | `null` | — |
| | `use_svg_icons` / `hardware_acceleration` | `false` / `true` | — |
| | `anti_aliasing` | `"smooth"` | `off` · `smooth` · `high_quality` |
| | `canvas_bg_mode` | `"dark_neutral"` | `dark_neutral` · `charcoal` · `light_neutral` · `custom` |
| | `canvas_bg_custom` | `"#202024"` | `#RRGGBB` |
| `workspace` | `default_doc_width` / `default_doc_height` | `1920` / `1080` | 16 – 16 384 |
| | `show_rulers` / `show_guides` / `show_grid` | `true` / `true` / `false` | — |
| | `grid_spacing_px` | `32` | 4 – 512 |
| | `remember_ui_state` | `true` | — |
| | `backup_on_save` | `true` | — |
| | `min_width_pt` / `min_height_pt` | `960` / `620` | 640 – 2560 / 420 – 1600 |
| | `right_sidebar_width` | `288` | 220 – 560 |
| `performance` | `undo_budget_mib` / `undo_max_steps` | `256` / `64` | 16–4096 / 4–512 |
| | `cpu_tile_cache_mib` / `gpu_tile_budget_mib` / `thumb_cache_mib` | `128` / `96` / `16` | 16–2048 / 16–1024 / 4–256 |
| `quick_actions` | `active` | `new_document, open_file, save, separator, undo, redo, separator, add_layer, fit_view, actual_size, toggle_rulers, toggle_grid` | danh sách id hợp lệ |
| | `pinned` | `new_document, open_file, save, undo, redo` | danh sách id hợp lệ |
| `apps` | `viewer.mode` / `manager.mode` | `photon_built_in` / `photon_built_in` | `photon_built_in` · `system_default` · `custom` |

### 3.4 `ViewerQuickActionId` — 32 mục

Giá trị hợp lệ trong `quick_actions.active` / `pinned` (serde dùng `snake_case`):

```text
separator    spring       open_file     open_folder   refresh
zoom_group   zoom_in      zoom_out      actual_size   fit_window
action_group flip_h       flip_v        nav_group     prev
fullscreen   next         rotate_left   rotate_right  reset_rotate
view_mode_group  view_single  view_dual  view_manhwa  reader_options
filmstrip    color_adjust  info         inspector     edit
quick_edit   back_to_manager
```

Quy tắc `sanitized()`:

- `separator` và `spring` được lặp lại; spring ở biên hoặc liền nhau bị gộp còn một.
- Alias migrate: `open` → `open_file`, `back_to_browser` → `back_to_manager`.
- Trường cũ `quick_actions.align` / `show_left_open` chỉ còn để đọc config cũ, tự biến mất khi ghi lại.
- `pinned` = nhóm **ưu tiên khi toolbar hẹp**: mọi nút không ghim bị rút dần (theo `DEMOTION_ORDER`)
  trước, nút ghim chỉ bị rút khi cực hẹp. `pinned` **không** đặt nút lên đầu danh sách — thứ tự hiển
  thị do `active` quyết định. `separator`/`spring` không hợp lệ trong `pinned` và bị loại bỏ;

---

## 4. `ui_state.json` — trạng thái giao diện theo instance

Ghi khi đóng app nếu `remember_ui_state = true`. **Không** dùng để cấu hình lâu dài; xoá tệp =
khôi phục bố cục mặc định mà giữ nguyên `config.json`.

| Trường (Viewer) | Ý nghĩa |
|---|---|
| `window_width`, `window_height`, `window_maximized` | kích thước & maximize |
| `show_info`, `show_inspector`, `show_filmstrip` | trạng thái panel |
| `show_color_panel`, `show_region_panel`, `show_quick_edit_panel` | panel đặc thù |
| `sidebar_order`, `sidebar_collapsed` | thứ tự & thu gọn panel |
| `sidebar_floating`, `sidebar_floating_rects` | panel đã tách nổi + toạ độ |
| `last_monitor_w_pt`, `last_monitor_h_pt`, `last_native_ppp_milli` | cache để `AutoFit` đúng ngay frame đầu |

Editor lưu bố cục sidebar trong `right_dock_groups` của `ui_state.json` theo instance.
Mỗi nhóm giữ thứ tự tab và tab đang mở. Bố cục mặc định gồm nhóm
`tool_options`, `properties`, `history` ở trên và `layers` ở dưới. Editor đọc bố cục cũ
qua migration khi chưa có nhóm tab đã lưu. Dùng **Window → Reset Workspace** để đặt lại.

---

## 5. Tệp khác

| Tệp | Nội dung | Xoá được? |
|---|---|---|
| `journal/commands.jsonl` | mọi lệnh đã chạy (replayable) | Có — mất khả năng replay |
| `logs/*.jsonl` | log có cấu trúc (`*ctl logs --last N`) | Có |
| `screenshots/*.png` | ảnh debug | Có |
| `recent.json` | danh sách mở gần đây | Có (`*ctl recent --clear`) |
| `cache/**/*.phth` | thumbnail cache trên đĩa (QOI) | Có — tự sinh lại |
| `cache/**/plugin-snapshots/` | snapshot tạm cho plugin (prune sau 10 phút) | Có |
| `instances/<id>/instance.json` | PID, socket, version của instance đang chạy | Chỉ khi app đã tắt |
| `control.sock` | socket IPC | Chỉ khi app đã tắt |

---

## 6. Biến môi trường

| Biến | App | Tác dụng |
|---|---|---|
| `PHOTON_VIEWER_PROFILE` / `PHOTON_MANAGER_PROFILE` / `PHOTON_EDITOR_PROFILE` | tương ứng | `prod` · `dev` · `sandbox` |
| `PHOTON_<APP>_SANDBOX_DIR` | tương ứng | gốc sandbox |
| `PHOTON_VIEWER_CONFIG` / `PHOTON_MANAGER_CONFIG` / `PHOTON_EDITOR_CONFIG` | tương ứng | trỏ tới `config.json` khác (cùng tác dụng với cờ `--config`) |
| `PHOTON_PLUGIN_DIRS` | Viewer | danh sách thư mục plugin, phân tách bằng `:` |
| `XDG_*` | tất cả | gốc thư mục |
| `WINIT_UNIX_BACKEND=x11` | tất cả | buộc chạy qua X11/Xwayland |

---

## 7. Sao lưu, khôi phục, đặt lại

```bash
APP=photon-image-viewer

# Sao lưu config + trạng thái + cache
tar -czf "$APP-backup.tgz" ~/.config/$APP ~/.local/state/$APP ~/.cache/$APP

# Khôi phục
tar -xzf "$APP-backup.tgz" -C ~

# Đặt lại chỉ config (giữ trạng thái UI)
photon-image-viewerctl-dev config init --force

# Đặt lại toàn bộ về mặc định
rm -rf ~/.config/$APP-dev ~/.local/state/$APP-dev ~/.cache/$APP-dev
```

> Đặt lại config sẽ xoá tuỳ chỉnh Quick Actions, bố cục sidebar, theme — nên sao lưu trước.
