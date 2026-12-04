# Đặc tả CLI, Cấu hình & MCP — Photon Image Suite (`CLI.md`)

> Phiên bản **`0.1.9-dev`** · Đối chiếu trực tiếp mã nguồn workspace (2026-12-04).
>
> Ba app dùng chung cú pháp; thay `viewer` ↔ `manager` ↔ `editor` trong tên binary và lệnh.
> Bản `-dev` (do `just install-dev` tạo) có hậu tố `-dev`, mặc định `profile = dev` và dùng config riêng.
> Bảng đường dẫn dữ liệu: [`CONFIG.md`](CONFIG.md).

```text
photon-image-viewer        photon-image-viewerctl        photon-image-viewer-headless
photon-image-manager       photon-image-managerctl       photon-image-manager-headless
photon-image-editor        photon-image-editorctl        photon-image-editor-headless
photon-mcp                 (Unified L1 Code Mode MCP Gateway cho toàn bộ suite)
```

| Binary | Vai trò | Phụ thuộc GUI? |
|---|---|---|
| `photon-image-<app>` | GUI (eframe + OpenGL) | Có |
| `photon-image-<app>ctl` | CLI/JSON controller qua IPC | **Không** |
| `photon-image-<app>-headless` | Chạy một lần, không cần display | **Không** |
| `photon-mcp` | Unified Code Mode MCP server (Rhai sandbox, L1) | **Không** |

---

## 1. Tham số dùng chung cho cả 3 app

### 1.1 Cờ toàn cục của `*ctl`

| Cờ | Mặc định | Ý nghĩa |
|---|---|---|
| `--profile <prod\|dev\|sandbox>` | theo build | chọn profile |
| `--sandbox-dir <PATH>` | — | gốc dữ liệu cách ly hoàn toàn |
| `--instance <ID>` | `default` | instance đích (khớp cửa sổ đang chạy) |
| `--timeout-ms <u64>` | `5000` | timeout IPC |
| `--expected-revision <u64>` | — | chỉ áp dụng nếu instance đang ở revision này |
| `--idempotency-key <KEY>` | — | chống gửi trùng khi retry |
| `--pretty` | — | in JSON nhiều dòng |

Mọi lệnh in **JSON chuẩn ra stdout**; exit code `0` = thành công, `!= 0` = lỗi.

### 1.2 Cờ khởi chạy GUI / headless

| Cờ | App | Ý nghĩa |
|---|---|---|
| `--profile`, `--sandbox-dir`, `--instance` | cả 3 | như trên |
| `--config <PATH>` | cả 3 | tệp config thay thế (hoặc `PHOTON_<APP>_CONFIG`) |
| `--new-window` | cả 3 app | mở cửa sổ mới thay vì chuyển tiếp |
| `--reuse-window` | **chỉ Viewer** | chuyển tệp sang cửa sổ `default` đang chạy qua IPC |
| `--io-mode <auto\|fast\|conservative\|manual>` | Viewer, Manager | chế độ I/O |
| `--max-dimension <N>` | **Viewer GUI + headless** | giới hạn cạnh dài lớn nhất khi giải mã (bảo vệ RAM) |
| `--reveal <PATH>` | Manager | mở thư mục cha và chọn sẵn tệp |
| `--no-default-doc` | Editor | không tạo tài liệu trống lúc khởi động |
| `--quiet-stderr` | cả 3 | tắt log chẩn đoán trên stderr |
| `<path>` (đối số vị trí) | cả 3 | tệp/thư mục cần mở |

Ví dụ:

```bash
photon-image-viewer photo.heic
photon-image-viewer ~/Pictures &
photon-image-viewer --reuse-window other.avif
photon-image-viewer --max-dimension 8192 huge.png          # chặn giải mã quá lớn
photon-image-viewer --profile sandbox --sandbox-dir /tmp/sb --instance demo a.png b.jpg
photon-image-viewer-headless --profile sandbox --sandbox-dir /tmp/sb --instance hl a.png
```

> **`--instance`**: với GUI Viewer, bỏ trống thì instance do `window.instance_mode` quyết định
> (`multi_window` → tự cấp `win-2`, `win-3`, …; `single_window_reuse` → luôn `default`). Truyền
> `--instance win-2` để ghim một instance cụ thể. Với `*ctl`, mặc định là `default` — phải trùng
> instance của cửa sổ đang chạy thì lệnh mới tới được.
> `--max-dimension` chỉ có ở **`photon-image-viewer`** và **`photon-image-viewer-headless`** (không có
> ở `viewerctl` hay 2 app khác): giới hạn cạnh dài khi giải mã để bảo vệ RAM.

---

## 2. `photon-image-viewerctl`

### 2.1 Truy vấn & trạng thái

```bash
photon-image-viewerctl status
photon-image-viewerctl capabilities
photon-image-viewerctl query [state|normalized-state|schema|io-diagnostics|filmstrip-status|
                              viewport-diagnostics|plugins|config|supported-formats|edits|print-destinations]
```

> `query` mặc định `state` khi bỏ trống. **Mọi** target của `query` đều đi qua IPC nên cần instance đang
> chạy. Lệnh đọc **offline** (không cần socket): `formats`, `recent`, `config path`, `config show`,
> `config validate`, `--version`. `plugin list` **cần** instance (discovery chạy trong core).

### 2.2 Mở & điều hướng

```bash
photon-image-viewerctl open <PATH>...      # tệp, thư mục, file:// URI
photon-image-viewerctl select <INDEX>      # chọn mục theo chỉ số trong playlist
photon-image-viewerctl next
photon-image-viewerctl previous
photon-image-viewerctl focus               # khôi phục cửa sổ & đưa lên trước
```

### 2.3 Zoom, pan, xoay, lật

```bash
photon-image-viewerctl zoom 1.5
photon-image-viewerctl pan --dx 24.0 --dy -12.0
photon-image-viewerctl actual-size
photon-image-viewerctl reset-view
photon-image-viewerctl rotate-left
photon-image-viewerctl rotate-right
photon-image-viewerctl reset-rotation
photon-image-viewerctl flip-horizontal
photon-image-viewerctl flip-vertical
```

### 2.4 Chế độ đọc

```bash
photon-image-viewerctl view-mode single|dual|vertical
photon-image-viewerctl reader-options [--rtl true|false] [--cover-separate true|false] \
    [--gap 8] [--manhwa-fit auto|width|original]
```

### 2.5 I/O, Filmstrip, format

```bash
photon-image-viewerctl io-mode auto|fast|conservative|manual
photon-image-viewerctl filmstrip                      # thống kê cache/viewport
photon-image-viewerctl filmstrip --visible true       # hiện (idempotent)
photon-image-viewerctl filmstrip --visible false      # ẩn & giải phóng VRAM thumbnail
photon-image-viewerctl filmstrip --clear-cache        # xoá RAM + GPU thumbnail cache
photon-image-viewerctl formats                        # bảng định dạng (offline, không cần instance)
photon-image-viewerctl recent [--clear]               # danh sách mở gần đây (offline)
```

### 2.6 Quick Edit stack (không phá huỷ)

```bash
photon-image-viewerctl edit rotate 90|180|270
photon-image-viewerctl edit flip horizontal|vertical
photon-image-viewerctl edit crop 0.1,0.1,0.5,0.5       # x,y,w,h trong 0..1
photon-image-viewerctl edit resize 1920x1080 [--resample nearest|bilinear|bicubic|gaussian|lanczos]
photon-image-viewerctl edit undo
photon-image-viewerctl edit redo
photon-image-viewerctl edit reset
photon-image-viewerctl edit apply --file request.json   # thay toàn bộ stack
photon-image-viewerctl query edits                      # xem stack hiện tại
```

### 2.7 Export & Print

```bash
photon-image-viewerctl export --output out.png [--format png|jpeg|webp|tiff|bmp|tga|qoi|gif|ico|
                          pnm|hdr|exr|farbfeld|pdf] [--quality 90] [quick-edit flags] [pdf flags]
photon-image-viewerctl print [--printer <QUEUE>] [--pdf-path out.pdf] [quick-edit flags] [pdf flags]
photon-image-viewerctl printers [--refresh]
```

**Quick-edit flags** (dùng cho `export`, `print`, và headless):

| Cờ | Ý nghĩa |
|---|---|
| `--rotate <0\|90\|180\|270>` | xoay theo chiều kim đồng hồ |
| `--flip-h` / `--flip-v` | lật ngang / dọc |
| `--crop <x,y,w,h>` | crop theo toạ độ chuẩn hoá `0..1` |
| `--resize <WxH>` | đổi kích thước tuyệt đối |
| `--resample <kernel>` | nearest / bilinear / bicubic / gaussian / lanczos |
| `--include-view-transform <true\|false>` | áp cả xoay/lật đang hiển thị (mặc định `true`) |

**PDF flags**: `--paper a4|letter|fit-to-image`, `--pdf-fit contain|cover|stretch`, `--pdf-margin <pt>`.

### 2.8 Plugin engine (NDJSON declaratively contributed)

```bash
photon-image-viewerctl plugin list [--refresh]
photon-image-viewerctl plugin run <PLUGIN_ID> [--action <ACTION_ID>] [--hook <HOOK>] [--panel <PANEL_ID>] \
    [--rect 0.1,0.1,0.4,0.3] [--param key=value]... [--target-region-id <ID>] [--no-wait]
photon-image-viewerctl plugin cancel [--job-id <ID>] [--plugin <PLUGIN_ID>]
```

Contract: với action vùng (`--rect`), Viewer crop ảnh (đã áp EXIF orientation) thành PNG snapshot
(≤ 8192 px) và **không** lộ `file_path` cho entry ảo (`.cbz`/`.zip`/`.pdf`) hoặc khi chưa cấp
`photon.cap.file_path.v1`. Plugin khai báo UI (sidebar panel, quick action toolbar, context menu,
options popover, tham số động `enabled_when`/`visible_when`/`swap_with`/`options_from_models`) và
`"apps": ["viewer"]` ngay trong `plugin.json` (ví dụ [`plugins/ocr-translate/`](../plugins/ocr-translate/plugin.json)).
Journal chỉ lưu checksum `fnv1a64:<16 hex>` trên descriptor (`PluginActionJournalEntry`), không chứa pixel.

Thư mục plugin: `$PHOTON_PLUGIN_DIRS` → `~/.local/share/photon[-dev]/plugins`.
Khởi động **không** quét thư mục plugin, **không** đọc `plugin.json`, **không** spawn tiến trình.

### 2.9 Debug & kiểm chứng tự động

```bash
photon-image-viewerctl debug screenshot [--output shot.png] [--min-revision N] [--min-generation N]
                                       [--wait-thumbnails] [--timeout-ms N]
photon-image-viewerctl debug ui-tree [--timeout-ms N]
photon-image-viewerctl debug inspect
photon-image-viewerctl debug action --target-id <SEMANTIC_ID> [--action click] [--timeout-ms N]
photon-image-viewerctl debug resize --width 1200 --height 775 --unit px|pt \
    [--unmaximize true|false] [--allow-below-min] [--timeout-ms N]
photon-image-viewerctl debug wake-up [--token <XDG_ACTIVATION_TOKEN>]
photon-image-viewerctl debug restore
photon-image-viewerctl debug unmaximize
```

### 2.10 Log, trace, journal, automation

```bash
photon-image-viewerctl logs [--last 50] [--request-id <ID>]
photon-image-viewerctl trace startup
photon-image-viewerctl trace request --id <ID>
photon-image-viewerctl journal export --output session.jsonl
photon-image-viewerctl journal replay --input session.jsonl [--stop-on-error]
photon-image-viewerctl automation run scenarios/smoke.json
```

> `logs` và `trace` chỉ có ở **Viewer** và **Manager**; **Editor không có** `logs`/`trace` (dùng
> `journal export` + `diagnostics` thay thế).

### 2.11 Cấu hình (offline) & thoát

```bash
photon-image-viewerctl config path
photon-image-viewerctl config show [--file <PATH>]
photon-image-viewerctl config init [--file <PATH>] [--force]
photon-image-viewerctl config validate [--file <PATH>]
photon-image-viewerctl quit
```

> `config show` in JSON một dòng. Muốn nhiều dòng đặt cờ **toàn cục** `--pretty` **trước** subcommand:
> `photon-image-viewerctl --pretty config show` (không phải `config show --pretty`).
> Bốn lệnh `config …` + `formats` + `recent` chạy được khi **không** có instance. `quit` thì cần instance
> (gửi `Shutdown` qua IPC, chờ cửa sổ thoát êm).

### 2.12 Headless one-shot

```bash
photon-image-viewer-headless <PATH>... [--export out.png] [--print] [quick-edit flags] [pdf flags]
photon-image-viewer-headless <PATH> --plugin <PLUGIN_ID> [--plugin-action <ID>] [--plugin-hook <HOOK>] \
    [--plugin-panel <PANEL_ID>] [--region-rect 0.1,0.1,0.4,0.3] [--plugin-param key=value]...
```

### 2.13 MCP

MCP đã chuyển sang cổng Code Mode thống nhất `photon-mcp` — xem [§5. Unified Code Mode MCP (`photon-mcp`)](#5-unified-code-mode-mcp-photon-mcp).

---

## 3. `photon-image-managerctl`

### 3.1 Truy vấn & cấu hình

```bash
photon-image-managerctl status
photon-image-managerctl capabilities
photon-image-managerctl query [state|normalized-state|schema|config|thumb-diagnostics|supported-formats]
photon-image-managerctl config path|show|init|validate
photon-image-managerctl formats
photon-image-managerctl recent [--clear]
photon-image-managerctl logs [--last N] [--request-id ID]
```

### 3.2 Điều hướng

```bash
photon-image-managerctl open <PATH>
photon-image-managerctl reveal <PATH>      # mở thư mục cha & chọn tệp
photon-image-managerctl up
photon-image-managerctl refresh
photon-image-managerctl focus
photon-image-managerctl select <PATH>...      # chọn mục theo đường dẫn
```

### 3.3 Hiển thị

```bash
photon-image-managerctl view-mode grid|list|details
photon-image-managerctl sort name|modified|size|kind [--order asc|desc]
photon-image-managerctl thumb-size xs|s|m|l|xl
photon-image-managerctl hidden true|false
photon-image-managerctl io-mode auto|fast|conservative|manual
```

### 3.4 Debug, journal, automation

```bash
photon-image-managerctl debug screenshot --output shot.png
photon-image-managerctl debug ui-tree
photon-image-managerctl debug inspect
photon-image-managerctl debug action --target-id <ID> --action <ACTION>   # cả hai đều bắt buộc
photon-image-managerctl debug resize --width 1200 --height 775 --unit px
photon-image-managerctl debug wake-up | restore | unmaximize
photon-image-managerctl journal export --output session.jsonl
photon-image-managerctl journal replay --input session.jsonl [--stop-on-error]
photon-image-managerctl automation run --scenario scenarios/manager.json
photon-image-managerctl quit
```

> Manager kết thúc bằng `quit` (gửi `Shutdown` qua IPC, cần instance đang chạy) — giống Viewer.
> MCP được phục vụ qua `photon-mcp` (xem [§5](#5-unified-code-mode-mcp-photon-mcp)).

---

## 4. `photon-image-editorctl`

### 4.1 Truy vấn & cấu hình

```bash
photon-image-editorctl status
photon-image-editorctl diagnostics
photon-image-editorctl query state|normalized-state|schema|config|diagnostics|supported-formats
photon-image-editorctl focus
photon-image-editorctl config path|show|init|validate
```

> `editor` `query` **bắt buộc** có target (không mặc định `state` như Viewer/Manager).

### 4.2 Tài liệu

```bash
photon-image-editorctl new-doc [--title <T>] [--width 1920] [--height 1080]
photon-image-editorctl open <PATH>            # .ora | .psd | ảnh thường
photon-image-editorctl import-layer <PATH>
photon-image-editorctl save [--path <PATH>]
photon-image-editorctl export <PATH> [--confirm-flatten] [--quality 92]
photon-image-editorctl close-doc <DOC_ID>
photon-image-editorctl select-doc <DOC_ID>
photon-image-editorctl rename-doc "Tiêu đề mới" [--doc-id <DOC_ID>]
photon-image-editorctl rename-file "ten-moi.ora" [--doc-id <DOC_ID>]
```

`export` từ chối ghi định dạng phẳng (PNG/JPEG…) khi tài liệu còn nhiều layer trừ khi có
`--confirm-flatten`; **luôn** chặn ghi đè lên tệp nguồn. `rename-file` đổi tên tệp thực tế cùng
thư mục (chặn ký tự đường dẫn và trùng tên) rồi đồng bộ `path`, `save_path`, `title`.

### 4.3 Layer, mask, clipping, history

```bash
photon-image-editorctl add-layer [--name "Ink"]
photon-image-editorctl add-layer-options [--name "Glow"] [--blend screen] [--opacity 0.8] [--clipped]
photon-image-editorctl delete-layer <ID>
photon-image-editorctl duplicate-layer <ID>
photon-image-editorctl rename-layer <ID> "Tên mới"
photon-image-editorctl reorder-layer <ID> <NEW_INDEX>
photon-image-editorctl select-layers <ID>... [--active <ID>]
photon-image-editorctl set-visibility <ID> true|false
photon-image-editorctl solo-visibility <ID>
photon-image-editorctl set-locked <ID> true|false
photon-image-editorctl set-alpha-lock <ID> true|false
photon-image-editorctl set-opacity <ID> 0.75 [--gesture-id op-1]
photon-image-editorctl set-blend-mode <ID> normal|multiply|screen|overlay|darken|lighten|difference
photon-image-editorctl move-layer <ID> <DX> <DY> [--gesture-id mv-1]
photon-image-editorctl add-mask <ID> [--mode reveal_all|hide_all|reveal_selection|hide_selection]
photon-image-editorctl remove-mask <ID>
photon-image-editorctl apply-mask <ID>
photon-image-editorctl invert-mask <ID>
photon-image-editorctl set-mask-enabled <ID> true|false
photon-image-editorctl set-mask-linked <ID> true|false
photon-image-editorctl move-mask <ID> <DX> <DY> [--gesture-id mm-1]
photon-image-editorctl set-edit-target <ID> pixels|mask
photon-image-editorctl load-selection-from-layer <ID> [--mode replace|add|subtract|intersect]
photon-image-editorctl load-selection-from-mask <ID> [--mode replace|add|subtract|intersect]
photon-image-editorctl transfer-mask <FROM_ID> <TO_ID> [--copy]
photon-image-editorctl set-clipped <ID> true|false
photon-image-editorctl set-tool move|object-select|hand|zoom|select-rect|select-ellipse|select-lasso|select-poly-lasso|select-magnetic-lasso|select-magic-wand|crop|brush|eraser|gradient|eyedropper|pen|path-select|text|shape
photon-image-editorctl crop-canvas <X0> <Y0> <X1> <Y1>
photon-image-editorctl resize-canvas <W> <H> [--anchor-x 0.5] [--anchor-y 0.5] [--background transparent|#RRGGBB]
photon-image-editorctl resize-image <W> <H> [--resample nearest|bilinear|bicubic|gaussian|lanczos] [--pad-color #RRGGBBAA]
photon-image-editorctl brush-stroke --points 10,10 120,80 [--kind brush|eraser] [--size 24] [--hardness 0.8] [--opacity 1.0] [--flow 1.0] [--spacing 0.15] [--color #FFFFFF]
photon-image-editorctl add-text-layer --text "Hello" [--x 100] [--y 100] [--font-size 48] [--color #FFFFFFFF]
photon-image-editorctl add-adjustment-layer <KIND> [--name "Curves 1"]
photon-image-editorctl auto tone|contrast|color
photon-image-editorctl adjust <SPEC_JSON>
photon-image-editorctl filter <SPEC_JSON>
photon-image-editorctl align <KIND> [--to auto|canvas|selection] --layer <ID...> [--layer <ID...>]
photon-image-editorctl distribute <KIND> [--gap N] --layer <ID...>
photon-image-editorctl add-vector-item --json <FILE> [--layer ID]
photon-image-editorctl object-align <KIND> --layer ID --items ID... [--to auto|canvas|selection|key-object --key-item ID]
photon-image-editorctl object-distribute <KIND> --layer ID --items ID... [--gap N]
photon-image-editorctl undo
photon-image-editorctl redo
photon-image-editorctl jump-history <INDEX>
photon-image-editorctl toggle-rulers | toggle-guides | toggle-grid
```

`--gesture-id` gộp nhiều lệnh liên tiếp (kéo opacity, kéo layer, kéo mask) thành **một** bước undo.

> `set-tool object-select` chọn công cụ **Select (V)**, `set-tool path-select` chọn **Path Select (Shift+P)**. Giá trị `move` được giữ để tương thích CLI và journal.

> Công cụ gồm `move`, `object-select`, `path-select`, `hand`, `zoom`, nhóm `select-*`, `crop`, `brush`, `eraser`, `gradient`, `eyedropper`, `pen`, `text`, `shape`; align/distribute có cả bản layer (`align`, `distribute`) và bản object (`object-align`, `object-distribute`).

### 4.4 Debug, journal, scenario

```bash
photon-image-editorctl debug ui-tree
photon-image-editorctl debug ui-action --target editor-canvas-stage --action zoom_by:1.33
photon-image-editorctl debug ui-action --target editor-canvas-stage --action pan:110,-65
photon-image-editorctl debug screenshot --output shot.png
photon-image-editorctl debug resize --width 1200 --height 775 --unit px
photon-image-editorctl debug wake-up | restore | unmaximize
photon-image-editorctl journal export --output session.jsonl
photon-image-editorctl journal replay --input session.jsonl [--stop-on-error]
photon-image-editorctl run-scenario <FILE>
photon-image-editorctl shutdown
```

> MCP được phục vụ qua `photon-mcp` (xem [§5](#5-unified-code-mode-mcp-photon-mcp)).

---

## 5. Unified Code Mode MCP (`photon-mcp`)

`photon-mcp` (crate L1 `crates/framework/fw-mcp`, `0%` phụ thuộc GUI/decoder/L2/L3) là máy chủ MCP
JSON-RPC 2.0 trên stdio (`protocolVersion = "2024-11-05"`) dùng chung cho **toàn bộ** ứng dụng Photon
(`viewer`, `manager`, `editor`, và bất kỳ app nào tạo mới qua `just new-app`).

```bash
photon-mcp [--profile prod|dev|sandbox] [--sandbox-dir <PATH>] [--app <ALIAS>] [--instance <ID>] [--timeout-ms 5000]
photon-mcp-dev              # wrapper kênh Dev (--profile dev)
```

| Tool | Chức năng |
|---|---|
| `photon_search` | Khám phá instance sống (`fw_shell::discover_live_instances`), thăm dò động `Query::Schema` (tự nhận diện serde tag `"type"` vs `"op"`/`"query"`), lọc schema `commands` / `queries` và manifest `plugins/*/plugin.json` theo từ khoá (`query`, `app`, `scope`, `limit`) |
| `photon_execute` | Chạy script **Rhai** nhiều bước trong sandbox cô lập (`max_operations = 50_000`, `0` I/O file/network) qua binding IPC: `apps()`, `status(app)`, `capabilities(app)`, `diagnostics(app)`, `query(app, target_or_map)`, `dispatch(app, cmd)`, `dispatch(app, cmd, args_map)`, `dispatch_raw(app, map)`, `dispatch_opts(app, map, opts)`, `ui_tree(app)`, `resize_window(app, w, h)`, `window_control(app, action)`, `debug(app, req_map)`, `sleep_ms(ms)` |
| `photon_screenshot` | Chụp framebuffer GUI thực tế và trả khối MCP `image/png` (base64) + metadata (`app`, `min_revision`, `min_generation`, `wait_thumbnails`, `include_image`, `timeout_ms`) |

Ví dụ kịch bản Rhai trong `photon_execute`:

```rhai
let r = dispatch("viewer", "next");
let st = query("viewer", "state");
#{ ok: r.response.ok, rev: r.response.revision, state: st.data }
```

---

## 6. Protocol & mã lỗi

- **IPC**: Unix domain socket (`control.sock`) hoặc named pipe trên Windows (`\\.\pipe\<dir>-<inst>-<hash>`).
  Payload: `Envelope<IpcRequest<C, Q>>`.
- **MCP**: JSON-RPC 2.0 trên stdio, protocol `2024-11-05`.
- **Journal**: JSONL, ghi `commands.jsonl`, replayable trừ lệnh bị đánh dấu.

| Exit code | Ý nghĩa |
|---|---|
| `0` | thành công (`ok: true`) |
| `1` | lỗi nghiệp vụ / IPC: `ok: false`, không kết nối được socket, instance không chạy, `invalid_identity` |
| `2` | lỗi tham số CLI do `clap` (subcommand/cờ không hợp lệ) |
| `≥ 128` | tiến trình bị signal (không phải `*ctl` tự trả) |

> `*ctl` chỉ trả `ExitCode::SUCCESS`/`ExitCode::FAILURE` (`0`/`1`); `2` do `clap` sinh ra trước khi vào
> `main`. **Không có** exit code riêng cho timeout IPC — hết `--timeout-ms` cũng là `1` (thông điệp
> JSON cho biết lý do). Kiểm chứng: `--bogus` → `2`, `--instance "bad id"` → `1`, không có server → `1`.

Khi lỗi, `stdout` vẫn là JSON có `ok: false` cùng trường `error`/`message` để script parse được.

---

## 7. Ví dụ tổng hợp

```bash
# 1. Đọc truyện CBZ, chế độ manga RTL, bật filmstrip
photon-image-viewer comics/vol1.cbz &
photon-image-viewerctl view-mode dual
photon-image-viewerctl reader-options --rtl true --cover-separate true --gap 8
photon-image-viewerctl filmstrip --visible true

# 2. Batch export headless: xoay + crop + resize
for f in inbox/*.png; do
  photon-image-viewer-headless "$f" --rotate 90 --crop 0.1,0.1,0.5,0.5 --resize 1024x1024 \
    --export "out/$(basename "$f")"
done

# 3. Xuất PDF A4 in thử
photon-image-viewerctl export --output out.pdf --format pdf --paper a4 --pdf-fit contain --pdf-margin 18

# 4. Chụp giao diện để báo lỗi
photon-image-viewerctl debug resize --width 1920 --height 1080
photon-image-viewerctl debug screenshot --output bug.png --wait-thumbnails
photon-image-viewerctl journal export --output session.jsonl

# 5. Scenario tự động
photon-image-viewerctl automation run scenarios/smoke.json

# 6. Từ Editor sang Viewer
photon-image-editorctl export /tmp/flat.png --confirm-flatten
photon-image-editorctl debug ui-action --target editor-canvas-stage --action pan:110,-65
```

## Editor object-first commands (0.1.9-dev)

Các lệnh JSON dưới đây chạy qua `photon-image-editorctl run-scenario` và được ghi vào journal để replay.

- `transform_objects`: move/transform cross-layer object selection trong 1 undo (`targets` gồm `layer` hoặc `vector_item`).
- `delete_objects`: xóa hỗn hợp layer-object/vector-item trong 1 undo.
- `rename_vector_item`, `set_vector_item_visible`, `set_vector_item_locked`, `reorder_vector_item`: metadata child row.
- `rasterize_shape_to_new_layer`: commit shape vào raster layer mới bằng `Batch(AddLayer + tile delta)`, 1 undo.
- `move_vector_path_nodes` nhận `nodes` với `layer_id`, `item_id`, `cmd_idx`, `slot`, và tọa độ cục bộ tuyệt đối `x`, `y`. Slot `0` là anchor, slot `1` và `2` là tay nắm Bézier. Các lần gọi liên tiếp có cùng `gesture_id` gộp thành một bước Undo. Sửa node trên shape chuyển shape thành path trong cùng bước Undo.
