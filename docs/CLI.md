# Đặc tả CLI, Per-App Config & MCP Contract (`CLI.md`)

> **Ghi chú giai đoạn**: Cú pháp dưới đây áp dụng cho cả Image Viewer (`photon-image-viewer*`), Image Manager (`photon-image-manager*`) và Image Editor (`photon-image-editor*`) ở phiên bản **`0.1.7-dev`**. Khi cài kênh Dev qua `just install-dev <viewer|manager|editor>`, các lệnh tương ứng mang hậu tố `-dev` và mặc định `profile = dev` với tệp cấu hình riêng từng app.

## 1. Khởi chạy Instance (`GUI` & `Headless`)

```bash
# Mở 1 ảnh đơn (mặc định AutoFit cửa sổ theo màn hình + quét nền các ảnh anh em; hỗ trợ HEIC/WebP/AVIF/JXL/SVG/RAW & file:// URI)
photon-image-viewer /path/to/photo.heic

# Mở nhiều ảnh trong nhiều cửa sổ song song (chế độ MultiWindow mặc định, tự cấp slot default / win-2 / win-3...)
photon-image-viewer /path/to/a.png &
photon-image-viewer /path/to/b.webp &

# Hoặc dùng chế độ tái sử dụng 1 cửa sổ qua IPC (< 4 ms) bằng cờ hoặc config.window.instance_mode = "single_window_reuse"
photon-image-viewer --reuse-window /path/to/c.avif

# Mở cả một thư mục ảnh trực tiếp (chấp nhận cả URI file://%20... hoặc đường dẫn thường)
photon-image-viewer /path/to/photos_folder

# Mở danh sách nhiều tệp tường minh với instance chỉ định riêng
photon-image-viewer --profile sandbox --sandbox-dir /tmp/photon-sb --instance demo fixtures/a.png fixtures/b.jpg

# Chạy bản Headless thuần (0% dependency GUI, chạy sạch khi gỡ DISPLAY / WAYLAND_DISPLAY)
photon-image-viewer-headless --profile sandbox --sandbox-dir /tmp/photon-sb --instance headless fixtures/a.png
```

Tham số dùng chung:
- `--profile <dev|prod|sandbox>` (hoặc `PHOTON_VIEWER_PROFILE` / `PHOTON_VIEWER_SANDBOX_DIR`)
- `--sandbox-dir <PATH>`
- `--instance <ID>` (nếu truyền tường minh sẽ gắn chặt slot; nếu bỏ trống trên GUI sẽ áp dụng `config.window.instance_mode`: `MultiWindow` / `SingleWindowReuse`)
- `--new-window` / `--reuse-window` (ghi đè nhanh `config.window.instance_mode`)
- `--config <PATH>` (hoặc `PHOTON_VIEWER_CONFIG`; mặc định nạp `~/.config/photon-image-viewer[-dev]/config.json`)
- `--io-mode <auto|fast|conservative|manual>`

## 2. Lệnh điều khiển `photon-image-viewerctl`

Mọi lệnh đều xuất JSON chuẩn ra `stdout`, trả mã thoát `0` khi thành công và `!= 0` khi có lỗi. Thêm `--pretty` để in đẹp JSON nhiều dòng.

```bash
# 1. Quản lý cấu hình độc lập, định dạng hỗ trợ & lịch sử mở (chạy offline tức thì)
photon-image-viewerctl --pretty config path
photon-image-viewerctl --pretty config show
photon-image-viewerctl --pretty config init
photon-image-viewerctl --pretty config validate
photon-image-viewerctl --pretty formats
photon-image-viewerctl --pretty recent [--clear]

# 2. Trạng thái, khả năng hỗ trợ & truy vấn chẩn đoán
photon-image-viewerctl status
photon-image-viewerctl capabilities
photon-image-viewerctl query state
photon-image-viewerctl query normalized-state
photon-image-viewerctl query io-diagnostics
photon-image-viewerctl query filmstrip-status
photon-image-viewerctl query viewport-diagnostics
photon-image-viewerctl query config
photon-image-viewerctl query supported-formats

# 3. Điều hướng ảnh, chế độ I/O & điều khiển Filmstrip (idempotent)
photon-image-viewerctl open /path/to/photo.jpg
photon-image-viewerctl select 2
photon-image-viewerctl next
photon-image-viewerctl previous
photon-image-viewerctl zoom 1.5
photon-image-viewerctl pan --dx 24.0 --dy -12.0
photon-image-viewerctl actual-size
photon-image-viewerctl reset-view
photon-image-viewerctl rotate-left
photon-image-viewerctl rotate-right
photon-image-viewerctl reset-rotation
photon-image-viewerctl flip-horizontal
photon-image-viewerctl flip-vertical
photon-image-viewerctl view-mode <single|dual|vertical>
photon-image-viewerctl reader-options [--rtl true|false] [--cover-separate true|false] [--gap 8] [--manhwa-fit auto|width|original]
photon-image-viewerctl focus
photon-image-viewerctl io-mode conservative
photon-image-viewerctl filmstrip                        # Xem thống kê cache/viewport (trả unsupported trên Headless)
photon-image-viewerctl filmstrip --visible true         # Hiện Filmstrip idempotent
photon-image-viewerctl filmstrip --visible false        # Ẩn Filmstrip & giải phóng ngay GPU textures
photon-image-viewerctl filmstrip --clear-cache          # Xoá RAM + GPU thumbnail cache

# 4. Gỡ lỗi, điều khiển cửa sổ (Resize / Wake-Up / Restore), Screenshot OpenGL & thao tác UI
photon-image-viewerctl debug screenshot --min-generation 1 --wait-thumbnails --output shot.png
photon-image-viewerctl debug ui-tree
photon-image-viewerctl debug inspect
photon-image-viewerctl debug action --target-id filmstrip-tile-2 --action click
photon-image-viewerctl debug resize --width 1200 --height 775 --unit px
photon-image-viewerctl debug wake-up
photon-image-viewerctl debug restore
photon-image-viewerctl debug unmaximize

# 5. Region plugin OCR & Translate (lazy discovery, snapshot PNG + descriptor, journal chỉ ghi checksum)
photon-image-viewerctl plugin list [--refresh]  # Liệt kê plugin đã phát hiện (stdout là 1 JSON duy nhất)
photon-image-viewerctl region-ocr run <ocr|translate|ocr-translate> --rect 0.1,0.1,0.4,0.3 \
    [--plugin <id>] [--source-lang auto] [--target-lang vi] [--no-wait]
photon-image-viewerctl region-ocr cancel [--job-id <id>]

# One-shot headless (cùng pipeline lõi, cùng journal/checksum)
photon-image-viewer-headless --profile sandbox --sandbox-dir /tmp/sb \
    --region-operation ocr-translate --region-rect 0.1,0.1,0.4,0.3 \
    --region-target-lang vi page.png

# 6. Nhật ký, dấu vết khởi động, xuất/phát lại journal, automation, MCP & thoát sạch
photon-image-viewerctl logs --last 50
photon-image-viewerctl trace startup
photon-image-viewerctl journal export --output session.jsonl
photon-image-viewerctl journal replay --input session.jsonl
photon-image-viewerctl automation run scenarios/smoke.json
photon-image-viewerctl mcp
photon-image-viewerctl quit
```

## 3. Công cụ MCP (`stdio` JSON-RPC 2.0 — Protocol `2024-11-05`, 12 Tools)

- `viewer_status`: Trả về readiness, instance metadata và revision hiện tại.
- `viewer_capabilities`: Trả về `CapabilitySet` thực tế của instance.
- `viewer_query`: Truy vấn `state`, `normalized_state`, `io_diagnostics`, `filmstrip_status`, `viewport_diagnostics`, `config`, `supported_formats` hoặc `schema`.
- `viewer_dispatch`: Gửi lệnh nghiệp vụ có kiểu (`open`, `open_files`, `select_index`, `next`, `previous`, `set_zoom`, `zoom_by`, `pan_by`, `reset_view`, `set_io_mode`).
- `viewer_filmstrip`: Xem `FilmstripDiagnostics` hoặc bật/tắt idempotent `visible: true|false` (trả `unsupported` khi nối vào instance headless).
- `viewer_screenshot`: Chụp khung hình OpenGL thật (hỗ trợ `min_revision`, `min_generation`, `wait_thumbnails`).
- `viewer_ui_tree`: Trả về cây ngữ nghĩa (`SemanticNode`) của các phần tử đang hiển thị trong viewport.
- `viewer_resize_window`: Resize cửa sổ an toàn qua Wayland/X11 (`width`, `height`, `unit`: `px|pt`, `unmaximize`, `allow_below_min`).
- `viewer_window_control`: Gửi `wake_up`, `restore`, `unmaximize`, `maximize`, `minimize` tới cửa sổ GUI.
- `viewer_diagnostics`: Tổng hợp trạng thái runtime, IPC, readiness milestones và lỗi gần nhất.
- `viewer_plugins`: Liệt kê plugin vùng đã phát hiện (lazy discovery; `refresh: true` đọc lại manifest).
- `viewer_region_job`: Chạy/huỷ job OCR/Translate trên hình chữ nhật nguồn chuẩn hoá `0..1`
  (`action`: `run|cancel`, `operation`: `ocr|translate|ocr_translate`, `rect`, `plugin_id`, `params`).

> **Region plugin contract**: Mỗi job nhận **PNG snapshot đã crop** + descriptor (không bao giờ nhận
> đường dẫn nguồn thô). Kết quả trả `ocr_blocks`/`translations` chuẩn hoá `0..1` và được vẽ overlay,
> **không bake vào pixel**. `RunRegionJob` trả `data = { journal, checksum }` với checksum FNV-1a 64
> chỉ trên descriptor (`fnv1a64:<16 hex>`) — journal không bao giờ chứa pixel. `PluginList`,
> `RunRegionJob`, `CancelRegionJob` không replayable; các lệnh state vùng thuần thì có.
> Plugin dirs: `PHOTON_PLUGIN_DIRS` → `~/.local/share/photon[-dev]/plugins`; trùng `id` bị từ chối
> (`duplicate_id`). Khởi động **không** quét thư mục plugin, **không** đọc `plugin.json`, **không** spawn tiến trình.

---

## 4. CLI & MCP cho `photon-image-managerctl`

```bash
# Khởi chạy Manager GUI hoặc Headless
photon-image-manager /path/to/library
photon-image-manager-headless --profile sandbox --sandbox-dir /tmp/sb --instance hl /path/to/library

# Điều hướng, hiển thị, sắp xếp & truy vấn Manager
photon-image-managerctl status
photon-image-managerctl query state
photon-image-managerctl query thumb-diagnostics
photon-image-managerctl open-folder /path/to/folder
photon-image-managerctl select /path/to/image.png
photon-image-managerctl view-mode grid | list | details
photon-image-managerctl sort name|modified|size|kind --order asc|desc
photon-image-managerctl thumb-size xs|s|m|l|xl
photon-image-managerctl debug ui-tree
photon-image-managerctl debug action --target-id btn-settings --action click
photon-image-managerctl debug resize --width 1200 --height 775 --unit px
photon-image-managerctl debug wake-up
photon-image-managerctl debug restore
photon-image-managerctl debug screenshot --output shot.png
photon-image-managerctl mcp     # MCP 2024-11-05 tools: manager_status, manager_query, manager_dispatch, manager_screenshot, manager_ui_tree, manager_resize_window, manager_window_control, manager_diagnostics
photon-image-managerctl quit
```

---

## 5. CLI & MCP cho `photon-image-editorctl`

```bash
# Khởi chạy Editor GUI hoặc Headless
photon-image-editor /path/to/project.ora
photon-image-editor-headless --profile sandbox --sandbox-dir /tmp/sb --instance hl /path/to/image.png

# Quản lý cấu hình độc lập (~/.config/photon-image-editor[-dev]/config.json) & chẩn đoán
photon-image-editorctl status
photon-image-editorctl diagnostics
photon-image-editorctl config path | show | init | validate
photon-image-editorctl query state | normalized-state | schema | config | diagnostics | supported-formats

# Tài liệu, mở/nhập/lưu/xuất an toàn
photon-image-editorctl new-doc --title "Canvas" --width 1920 --height 1080
photon-image-editorctl open /path/to/layered.psd
photon-image-editorctl import-layer /path/to/overlay.png
photon-image-editorctl save --path /path/to/project.ora
photon-image-editorctl export /path/to/delivery.png --confirm-flatten --quality 92
photon-image-editorctl close-doc 1
photon-image-editorctl select-doc 2

# Thao tác Layer, Mask, Clipping & History
photon-image-editorctl add-layer --name "Ink"
photon-image-editorctl duplicate-layer 2
photon-image-editorctl rename-layer 2 "Renamed"
photon-image-editorctl reorder-layer 2 0
photon-image-editorctl select-layers 1 2 --active 2
photon-image-editorctl move-layer 2 24 -12 --gesture-id mv-1
photon-image-editorctl set-opacity 2 0.75 --gesture-id op-1
photon-image-editorctl set-blend-mode 2 multiply   # normal|multiply|screen|overlay|darken|lighten|difference
photon-image-editorctl set-visibility 2 true
photon-image-editorctl set-locked 2 false
photon-image-editorctl set-alpha-lock 2 false
photon-image-editorctl add-mask 2
photon-image-editorctl set-mask-enabled 2 true
photon-image-editorctl remove-mask 2
photon-image-editorctl set-clipped 2 true
photon-image-editorctl set-tool move               # move|hand|zoom
photon-image-editorctl undo
photon-image-editorctl redo
photon-image-editorctl jump-history 1

# Debug UI, Automation, Journal Replay & MCP 2024-11-05
photon-image-editorctl debug ui-tree
photon-image-editorctl debug ui-action --target editor-canvas-stage --action zoom_by:1.33
photon-image-editorctl debug ui-action --target editor-canvas-stage --action pan:110,-65
photon-image-editorctl debug resize --width 1200 --height 775 --unit px
photon-image-editorctl debug wake-up
photon-image-editorctl debug restore
photon-image-editorctl debug screenshot --output shot.png
photon-image-editorctl journal export --output session.jsonl
photon-image-editorctl journal replay --input session.jsonl --stop-on-error
photon-image-editorctl run-scenario scenarios/editor.json
photon-image-editorctl mcp     # MCP 2024-11-05 tools: editor_status, editor_state, editor_diagnostics, editor_dispatch, editor_resize_window, editor_window_control
photon-image-editorctl shutdown
```
