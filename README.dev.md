# Photon Image Suite — Developer Guide

Hướng dẫn cho lập trình viên và AI coding agent làm việc trên repository này.
Người dùng cuối: xem [README.md](README.md).

| | |
|---|---|
| Phiên bản | `0.1.9-dev` (`main` @ Object Select milestone, working tree sạch) |
| Ngôn ngữ | Rust `edition = "2024"`, Toolchain `1.100.0` (MSRV `1.95`) |
| UI | `egui 0.37` + `eframe 0.37` (Glow / OpenGL 3.3+) |
| Workspace | 32 package: 9 L1 + 5 L2 + 18 L3, **một** `Cargo.toml`, `resolver = "2"` |
| Baseline test | `just check` **4/4 PASS** + `verify_phase9_editor.py` **PASS** (`16k_sparse_50` = `17.84 MiB`, `0` idle GPU uploads) |
| Cổng CI (`HEAD`) | `check_deps.py` ✅ · `fmt --check` ✅ · `clippy -D warnings` ✅ · `test` ✅ |

---

## Mục lục

1. [Kiến trúc](#1-kiến-trúc)
2. [Bố cục repository](#2-bố-cục-repository)
3. [Lệnh wrapper (`just` + `scripts/app.py`)](#3-lệnh-wrapper-just--scriptsapppy)
4. [Quy trình cho AI agent](#4-quy-trình-cho-ai-agent)
5. [Automation](#5-automation)
6. [Kiểm chứng](#6-kiểm-chứng)
7. [Quy ước code](#7-quy-ước-code)
8. [Phiên bản, phát hành & CI](#8-phiên-bản-phát-hành--ci)
9. [Bản đồ tài liệu](#9-bản-đồ-tài-liệu)

---

## 1. Kiến trúc

### 1.1 Ba tầng, một workspace

```text
crates/
├── framework/                      L1  — hạ tầng miền-agnostic, 0% GUI, 0% decoder
│   ├── fw-protocol                 DTO, Envelope, versioning, CapabilitySet
│   ├── fw-storage                  AppBranding, AppIdentity, Profile, AppPaths (XDG), ghi nguyên tử
│   ├── fw-runtime                  actor AppCore, dispatch/query, journal hook, replay
│   ├── fw-observe                  logging, milestones, router, DebugRequest/Response, WindowControl
│   ├── fw-ipc                      IpcRequest/Response, unix socket + named pipe, NDJSON ≤ 1 MiB
│   ├── fw-cli                      helper CLI & JSON-RPC stdio MCP (McpServerConfig, print_json)
│   ├── fw-mcp                      Unified Code Mode MCP gateway (`photon-mcp`, sandbox Rhai, 0% L2/L3)
│   ├── fw-shell                    LaunchLock, InstanceRecord, discover_live_instances, PluginRegistry
│   └── fw-automation               Scenario engine (parse + run over IPC)
│
├── components/                     L2  — dùng chung giữa 3 app
│   ├── comp-image                  decode 21 nhóm, container cbz/zip/pdf, .ora, .psd, color LUT, encode
│   ├── comp-dir-scan               quét name-first 0 eager stat, browser, fs_ops, VolumeProfile
│   ├── comp-open                   bảng format/MIME, VirtualEntryRef, magic sniffer, resolve open inputs
│   ├── comp-egui-viewport          fit transform, TiledViewportPool, ThumbnailTexturePool, reader layout
│   └── comp-egui-kit               theme/DPI/font/icon, widgets, sidebar, dialogs, size_binding, plugin_ui
│
└── apps/                           L3  — mỗi app 6 crate
    ├── image-viewer/{protocol,core,host,headless,cli,gui}
    ├── image-manager/{protocol,core,host,headless,cli,gui}
    └── image-editor/{protocol,core,host,headless,cli,gui}
```

L1/L2 nối bằng **`path` dependency** trong `Cargo.toml` (`fw-protocol = { path = "crates/framework/fw-protocol" }`).
Ranh giới `L3 → L2 → L1` một chiều được giữ nghiêm để **có thể** tách `photon-framework` ra repo riêng
sau này mà không sửa L3. Hiện tại `Cargo.lock` **không** tham chiếu repo ngoài nào.

Chi tiết: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · API L2: [docs/COMPONENTS.md](docs/COMPONENTS.md).

### 1.2 Ranh giới 6-crate (bắt buộc, có cổng tự động)

| Crate | Được phép | Tuyệt đối không |
|---|---|---|
| `*-protocol` | `serde`, `schemars`, DTO thuần | `tokio`, `fw-runtime`, GUI, decoder |
| `*-core` | `comp-image`, `comp-dir-scan`, `fw-*` (không GUI) | `egui`, `eframe`, `rfd`, `comp-egui-*`, `*-gui` |
| `*-host` | `core`, `fw-ipc`, `fw-runtime` | GUI |
| `*-headless` | `core`, `host` | GUI |
| `*-cli` (`*ctl`) | `fw-cli`, `fw-ipc`, `fw-protocol`, `comp-open` | GUI (`egui`, `eframe`, `comp-egui-*`, …), decoder (`image`, `png`, `comp-image`, `jxl-oxide`, `resvg`, `psd`), `fw-runtime`, `*-core`, `*-host`, `*-gui` |
| `*-gui` | tất cả | — |

Cổng: `python3 scripts/check_deps.py` chạy `cargo tree -e normal,build` cho **từng** package để bắt
cả phụ thuộc **bắc cầu**, không chỉ `Cargo.toml` trực tiếp. Tự chạy trong `just check` và CI.
Danh sách crate bị cấm nằm ở đầu tệp (`FORBIDDEN_GUI_CRATES`, `FORBIDDEN_IMAGE_CRATES`).

### 1.3 Luồng thực thi một lệnh

```text
CLI (*ctl) ─┐
MCP (stdio) ─┤                      ┌─► decode (comp-image)
Scenario ────┼── IPC ──► host ──► AppCore actor ─┼─► scan (comp-dir-scan)
GUI (egui) ──┘             │        │            ├─► edit stack (viewer-core / editor-core)
                           │        │            └─► plugin host (viewer-core::plugin_host)
                           │        └─► journal (JSONL, replayable)
                           └─► events (state, generation) ──► GUI repaint-on-demand
```

Mọi nguồn lệnh đi qua **cùng một** `AppCore` → hành vi giống hệt thao tác tay, và mọi lệnh đều vào
journal. Không có đường thực thi thứ hai để lệch hành vi.

### 1.4 Vài cơ chế then chốt

| Cơ chế | Tóm tắt |
|---|---|
| Zero-wait open | Giải mã ảnh chính ngay ở foreground; quét thư mục cha chạy nền rồi hợp nhất quanh `ItemId`, không decode lại, không giật zoom |
| `VolumeIoGate` | Ngân sách I/O theo thiết bị: tmpfs/SSD = `Fast` (prefetch + 2 worker), HDD/NTFS/FUSE/Network = `Conservative` (1 nền, không prefetch) |
| Decode 3 tầng | `SingleTexture` (1 texture + mipmap) → `TiledLod` (pyramid 512×512, upload tile trong viewport) → `StreamedOverview` (`O(width)`, RSS bounded) |
| Filmstrip | Mặc định OFF (0 B); bật thì ảo hoá `O(visible)`, RAM/GPU LRU 32 MiB, ≤ 3 upload/frame, xoá VRAM khi ẩn |
| Editor tile | `TiledSurface` 256×256 **sparse CoW**; layer trống trên 16K×16K = 0 tile; duplicate chỉ clone `Arc` |
| Compositor | `CompositorWorker` ngoài UI thread, chỉ composite tile bẩn, huỷ job khi đổi doc/generation, 0 idle upload |
| Ghi tệp | `.tmp` → `rename` nguyên tử, bản cũ thành `.bak`; chặn ghi đè tệp nguồn |
| Identity | `AppBranding` + `Profile` + `instance_id` → `AppPaths`; Prod/Dev chạy song song không đụng nhau |

---

## 2. Bố cục repository

```text
photon/
├── Cargo.toml                 workspace (32 package: 9 L1 + 5 L2 + 18 L3; default-members = 7 crate mcp+gui+cli)
├── justfile                   wrapper recipe (mỏng, gọi scripts/app.py)
├── AGENTS.md                  luật phát triển cho AI agent (đọc đầu mỗi phiên)
├── README.md                  tài liệu người dùng
├── README.dev.md              tài liệu này
├── crates/
│   ├── framework/             L1 (8 crate) + AGENTS.md
│   ├── components/            L2 (5 crate) + AGENTS.md
│   └── apps/
│       ├── image-viewer/      + AGENTS.md, 6 crate
│       ├── image-manager/     + AGENTS.md, 6 crate
│       └── image-editor/      + AGENTS.md, 6 crate
├── scripts/
│   ├── app.py                 wrapper build/test/run/install/install-dev/new (1652 dòng)
│   ├── check_deps.py          cổng ranh giới phụ thuộc L1/L2/L3
│   ├── bump_version.py        tăng version theo phase
│   ├── archive_walkthrough.py xoay vòng lịch sử phase
│   ├── verify_*.py            10 script kiểm chứng E2E (gồm verify_window_guard.py)
│   └── bench_*.py             1 script benchmark (bench_phase3_storage.py)
├── scenarios/smoke.json       scenario automation mẫu
├── packaging/linux/            .desktop.in + icon SVG cho Prod và .Dev
├── .agents/skills/            3 skill: image-{viewer,manager,editor}-engineer
├── .github/workflows/ci.yml   linux-check + windows-core-cli-check
└── docs/                      ARCHITECTURE, CLI, CONFIG, COMPONENTS, STATE,
                               TEST-REPORT, WALKTHROUGH, HANDOFF, plans/, archive/
```

---

## 3. Lệnh wrapper (`just` + `scripts/app.py`)

`justfile` chỉ là lớp mỏng — toàn bộ logic nằm ở `scripts/app.py`, gọi trực tiếp được:

```bash
python3 scripts/app.py <command> [app] [flags]
```

Tên app: `viewer` · `manager` · `editor` · `all` · **tên app tự tạo** (xem §3.6).

### 3.1 Tra cứu app

```bash
just apps                    # JSON: app, implemented, packages {gui,cli,headless}, binaries {prod,dev}, MIME count, config paths
```

### 3.2 Build

| Recipe | Tương đương | Ghi chú |
|---|---|---|
| `just build viewer` | `app.py build viewer` | debug, `--role gui` mặc định = **gui + cli** |
| `just build-release viewer` | `app.py build viewer --release` | tối ưu |
| `just build-headless viewer` | `app.py build viewer --role headless` | **0%** crate GUI được biên dịch |
| `just build-cli viewer` | `app.py build viewer --role cli` | chỉ binary CLI |

Cờ của `build`: `--release`, `--role {gui,headless,cli,full}`, `--with-headless`.

| `--role` | Crate được build |
|---|---|
| `gui` (mặc định) | `*-gui` + `*-cli` |
| `cli` | `*-cli` |
| `headless` | `*-headless` + `*-cli` |
| `full` | cả 3 binary |

```bash
just build all --with-headless            # 3 app, gui + cli + headless
just build editor --role full --release   # chỉ Editor, optimized, đủ 3 binary
```

### 3.3 Test & check

| Recipe | Tương đương |
|---|---|
| `just test` (mặc định `all`) | `app.py test all` — `cargo test -p` các crate của app, `--role full` |
| `just test viewer -- --nocapture` | chuyển tiếp tham số sau `--` cho `cargo test` |
| `just check` | dep gate + `cargo fmt --check` + `clippy -D warnings` + `cargo test --workspace` |

Cờ của `test`: `--release`, `--role {gui,headless,cli,full}`.
`app.py check <app>` chạy cổng rút gọn cho **một** app (dep gate + fmt + clippy + test của app đó).

### 3.4 Chạy

| Recipe | Tương đương | Ghi chú |
|---|---|---|
| `just run viewer -- /path/a.png` | `app.py run viewer` | build lại (trừ `--skip-build`) rồi chạy |
| `just dev viewer` | `app.py dev viewer` | build debug + chạy profile `dev` |
| `just dev viewer --install` | thêm `--install` | stage wrapper `-dev` vào `~/.local` trước khi chạy |

Cờ của `run`: `--role {gui,headless,cli}`, `--release`, `--profile <dev|prod|sandbox>`, `--skip-build`.
Cờ của `dev`: `--role`, `--install`, `--skip-build`.

### 3.5 Cài đặt

| Recipe | Tương đương | Đích |
|---|---|---|
| `just install viewer` | `app.py install viewer` | `/usr/local` (sudo) |
| `just install-user all` | `app.py install all --user` | `~/.local` |
| `just install-dev viewer` | `app.py install-dev viewer` | `~/.local`, kênh `-dev` |
| `just relink-dev viewer` | `app.py install-dev viewer --skip-build` | chỉ re-stage (~25 ms) |
| `just uninstall viewer` | `app.py uninstall viewer` | `/usr/local` |
| `just uninstall-user all` | `app.py uninstall all --user` | `~/.local` |
| `just uninstall-dev viewer` | `app.py uninstall-dev viewer` | gỡ kênh `-dev` |

Cờ của `install` (`--user` / `--set-default` **chỉ** có ở lệnh này):

| Cờ | Lệnh | Ý nghĩa |
|---|---|---|
| `--prefix <PATH>` | cả hai | ghi đè prefix (mặc định `/usr/local`) |
| `--user` | `install` | cài vào `~/.local`, không cần root |
| `--set-default` | `install` | đặt Viewer làm handler `xdg-mime` mặc định |
| `--release` | `install-dev` | wrapper trỏ `target/release` thay vì `target/debug` |
| `--link` / `--copy` | `install-dev` | wrapper `exec` trực tiếp (**mặc định**) hay copy binary vào `libexec/` |
| `--with-headless` | cả hai | cài kèm binary headless |
| `--skip-build` | cả hai | không chạy `cargo build` |
| `--full-icons` | `install-dev` | rasterize 7 cỡ PNG icon + `gtk-update-icon-cache` (mặc định bỏ qua cho nhanh) |

> `just install-user` = `app.py install --user` (cài Prod vào `~/.local`, không cần root).
> `install-dev` **luôn** ghi vào `~/.local`, nên không có `--user`; muốn đổi chỗ thì dùng `--prefix`.

**Hành vi của `install-dev` (kênh song song)**

1. Build debug (`--role gui` + `--with-headless` nếu yêu cầu).
2. Ghi wrapper `~/.local/bin/photon-image-<app>[-ctl|-headless]-dev` là shell script:
   ```sh
   #!/bin/sh
   export PHOTON_<APP>_PROFILE="${PHOTON_<APP>_PROFILE:-dev}"
   exec "/…/target/debug/photon-image-<app>" "$@"
   ```
   → mỗi lần `cargo build` là wrapper dùng binary mới ngay.
3. Ghi `~/.local/share/applications/io.github.tienv2i.Photon.<App>.Dev.desktop`
   với `StartupWMClass=…Dev` và icon nhãn **DEV**, nên taskbar tách hoàn toàn khỏi bản Prod.
4. Stage icon SVG (và PNG nếu `--full-icons`).
5. Không bao giờ ghi vào `~/.config`; dữ liệu người dùng giữ nguyên khi cài lại/gỡ.

### 3.6 Tạo app mới

```bash
just new-app batch-worker
just new-app ocr-runner --display-name "Photon OCR Runner" \
    --app-id io.github.tienv2i.Photon.OcrRunner --env-prefix PHOTON_OCR
```

Script sẽ:

1. Tạo `crates/apps/<name>/{protocol,core,host,headless,cli,gui}` với `Cargo.toml`, `src/lib.rs`/`main.rs`,
   `AppBranding` + `AppIdentity`, CLI khung, GUI `eframe` tối thiểu.
2. Thêm 6 crate vào `[workspace] members` và `[workspace.dependencies]`.
3. Thêm `crates/apps/<name>/{gui,cli}` vào `default-members` (hiện có 6 mục: `gui`+`cli` của 3 app gốc).
4. `scripts/app.py` và `scripts/check_deps.py` **tự phát hiện** app mới (không cần sửa registry).

Kiểm ngay sau khi scaffold:

```bash
cargo check -p <prefix>-gui -p <prefix>-cli
python3 scripts/check_deps.py     # phải PASS ngay từ đầu
```

### 3.7 Tiện ích khác

```bash
just config-path dev              # đường dẫn config.json + ui_state.json của Viewer
just bump-phase                   # 0.1.7-dev -> 0.1.8-dev (không bao giờ 1.0.x)
just bump-phase --self-test       # chạy 13 kịch bản chuyển bậc của bump_version.py
python3 scripts/archive_walkthrough.py   # chuyển phase cũ sang docs/archive/walkthrough-archive.md
```

`bump-phase` mặc định chỉ tăng `patch`; quy tắc chuyển bậc đầy đủ:
`0.1.9-dev → 0.2.0-dev`, `… → 0.9.9-dev → 0.1.0-alpha → 0.1.0-beta`. Không bao giờ `1.0.0`.

---

## 4. Quy trình cho AI agent

### 4.1 Đọc gì trước khi bắt đầu

| Thứ tự | Tệp | Khi nào |
|---|---|---|
| 1 | [`AGENTS.md`](AGENTS.md) | **luôn luôn**, đầu mỗi phiên |
| 2 | [`docs/HANDOFF.md`](docs/HANDOFF.md) | **luôn luôn** — trạng thái phiên trước, việc đang dở |
| 3 | `crates/apps/<app>/AGENTS.md` + `.agents/skills/<app>-engineer/SKILL.md` | khi sửa một app |
| 4 | [`crates/framework/AGENTS.md`](crates/framework/AGENTS.md) / [`crates/components/AGENTS.md`](crates/components/AGENTS.md) | khi sửa L1 / L2 |
| 5 | [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) · [`docs/CLI.md`](docs/CLI.md) · [`docs/CONFIG.md`](docs/CONFIG.md) | khi cần hiểu sâu cơ chế |
| 6 | [`docs/plans/technical-debt-and-remaining-work.md`](docs/plans/technical-debt-and-remaining-work.md) | khi chọn việc tiếp theo |

Ba skill có sẵn trong `.agents/skills/`: `image-viewer-engineer`, `image-manager-engineer`,
`image-editor-engineer` — mỗi skill kèm KPI hiệu năng và checklist kiểm chứng riêng cho app đó.

### 4.2 Lệnh agent **được phép** tự chạy

| Mục đích | Lệnh |
|---|---|
| Kiểm một crate vừa sửa | `cargo check -p <crate>` |
| Test một crate | `cargo test -p <crate>` |
| Cổng đầy đủ | `just check` |
| Build app | `just build <app> --with-headless` |
| Cài bản dev | `just install-dev <app>` |
| Smoke CLI offline trên sandbox | `*ctl --sandbox-dir /tmp/x formats` · `config init` · `config validate` |
| Chạy scenario | `*ctl automation run scenarios/smoke.json` |
| Chụp cửa sổ | `*ctl debug screenshot --output shot.png` |
| Lấy cây widget | `*ctl debug ui-tree` |
| Bấm widget theo semantic id | `*ctl debug action --target-id <id> --action click` (Viewer/Manager) · `*ctl debug ui-action --target <id> --action click` (Editor) |
| Đổi cỡ cửa sổ | `*ctl debug resize --width 1200 --height 775 --unit px` (`--allow-below-min` để phá sàn) |
| Đánh thức / khôi phục cửa sổ | `*ctl debug wake-up [--token <TOKEN>]` · `*ctl debug restore` · `*ctl debug unmaximize` |
| Xuất journal để tái hiện | `*ctl journal export --output session.jsonl` |

### 4.3 Việc agent **phải dừng** và nhờ người dùng

Theo `AGENTS.md` §2.1 — nêu rõ *cần gì – vì sao – cách làm – tiêu chí kiểm chứng*, rồi chờ:

- Kéo-thả/gỡ tile cứng trên WM khi compositor từ chối resize.
- Kiểm dưới `min_inner_size` mà không dùng cờ debug.
- Đổi theme desktop, đổi độ phân giải, đổi layout WM.
- Sửa `config.json` của người dùng.
- Bất kỳ thao tác cần quyền root.
- Kiểm chứng giao diện bằng mắt (theo chính sách phiên 2026-11-30).

**Không** dựng workaround (Xvfb, script DBus/WM, `kwinrulesrc`, vá config người dùng) để đủ checklist.

### 4.4 Quy ước ghi kết quả

- `[auto]` — agent đã chạy được và chạy thật; ghi **số liệu thực đo**.
- `[manual]` — cần người dùng; ghi “chưa kiểm chứng + lý do”.
- **Không bao giờ** tuyên bố PASS cho thứ chưa chạy.

Khi bỏ qua kiểm chứng đầy đủ, ghi vào commit/PR: “chưa chạy full verification + lý do”.

---

## 5. Automation

Ba cách tự động hoá, cùng chạy trên một `AppCore` nên hành vi giống hệt thao tác tay.

### 5.1 Scenario JSON (`fw-automation`)

```jsonc
{
  "name": "viewer-smoke",
  "steps": [
    { "step": "wait_status", "require_content_ready": true, "timeout_ms": 4000 },
    { "step": "query_assert", "query": { "type": "state" }, "pointer": "/current_index", "equals": 0 },
    { "step": "dispatch", "command": { "type": "next" }, "expect_ok": true },
    { "step": "wait_status", "min_generation": 2, "timeout_ms": 4000 },
    { "step": "query_assert", "query": { "type": "state" }, "pointer": "/current_index", "equals": 1 },
    { "step": "dispatch", "command": { "type": "set_zoom", "zoom": 1.5 }, "expect_ok": true },
    { "step": "screenshot", "min_generation": 2, "allow_unsupported": true, "timeout_ms": 4000 }
  ]
}
```

Bảng bước — tag `step`:

| `step` | Trường | Tác dụng |
|---|---|---|
| `dispatch` | `command`, `expected_revision?`, `expect_ok?` | gửi một `ViewerCommand` / `ManagerCommand` / `EditorCommand` |
| `query_assert` | `query`, `pointer` (RFC 6901), `equals` | truy vấn rồi so sánh giá trị tại JSON pointer |
| `wait_status` | `min_revision?`, `min_generation?`, `require_content_ready?`, `require_gui_frame?`, `timeout_ms` (mặc định 5000) | chờ instance đạt trạng thái |
| `screenshot` | `min_revision?`, `min_generation?`, `output?`, `allow_unsupported`, `timeout_ms` | chụp framebuffer OpenGL thật |
| `resize_window` | `width`, `height`, `unit?`, `unmaximize?`, `allow_below_min?`, `allow_unsupported?` | đổi cỡ cửa sổ qua state machine an toàn |
| `window_control` | `action`, `activation_token?`, `allow_unsupported?` | `wake_up` / `restore` / `unmaximize` / `maximize` / `minimize` |

Chạy:

```bash
photon-image-viewerctl-dev automation run scenarios/smoke.json          # tham số vị trí
photon-image-managerctl-dev automation run --scenario scenarios/m.json  # cờ --scenario
photon-image-editorctl-dev run-scenario scenarios/editor.json           # Editor dùng tên khác
```

Kết quả trả `ScenarioReport` (`name`, `ok`, `steps_executed`, danh sách `ScenarioStepResult`), exit code
khác `0` khi có bước fail. `allow_unsupported: true` bỏ qua bước không hỗ trợ (ví dụ `screenshot` trên
headless) mà không đánh fail cả scenario.

> Editor hiện **chưa có** subcommand `automation`; dùng `run-scenario <FILE>`.

### 5.2 Journal & Replay

Mọi lệnh ghi vào `journal/commands.jsonl` của instance. Replay tái tạo đúng chuỗi thao tác **không
cần GUI** — công cụ tái hiện bug:

```bash
*ctl journal export --output session.jsonl      # --output bắt buộc ở cả 3 app
*ctl journal replay --input session.jsonl [--stop-on-error]
```

Lệnh không replayable (`viewer_plugins`, `viewer_plugin_action`, `cancel`, …) được đánh dấu và bị bỏ qua
khi replay. Bất biến khi thêm lệnh mới: **journal không chứa pixel hay payload lớn** — chỉ descriptor
và checksum `fnv1a64:<16 hex>`.

### 5.3 Unified Code Mode MCP server (`photon-mcp`)

Thay vì giữ 3 MCP server rời trên từng `*ctl`, Photon dùng **1 gateway L1 thống nhất (`fw-mcp` → `photon-mcp`)** theo kiến trúc Code Mode (sandbox **Rhai**), `0%` phụ thuộc GUI/decoder/L2/L3:

```bash
just build-mcp                                        # build riêng binary photon-mcp
photon-mcp-dev                                        # stdio JSON-RPC 2.0, protocol 2024-11-05 (--profile dev)
photon-mcp --profile sandbox --sandbox-dir /tmp/sb    # cô lập trong sandbox
```

| Tool | Chức năng |
|---|---|
| `photon_search` | Khám phá động instance đang chạy (`fw_shell::discover_live_instances`), thăm dò `Query::Schema` (tự nhận diện tag `"type"` vs `"op"`/`"query"`), lọc schema command/query và catalog `plugin.json` |
| `photon_execute` | Chạy script **Rhai** nhiều bước trong sandbox cô lập (`max_operations = 50_000`, 0 I/O file/mạng) qua các binding IPC: `apps()`, `status(app)`, `capabilities(app)`, `diagnostics(app)`, `query(app, target)`, `dispatch(app, cmd, args)`, `dispatch_raw`, `dispatch_opts`, `ui_tree(app)`, `resize_window(app, w, h)`, `window_control(app, action)`, `debug(app, req)`, `sleep_ms(ms)` |
| `photon_screenshot` | Chụp framebuffer GUI thực tế qua `DebugRequest::Screenshot` và trả khối `image/png` (base64) + metadata |

Mọi lệnh thay đổi trạng thái vẫn đi qua `IpcRequest` với `ClientKind::Mcp` và ghi đầy đủ vào journal. Khi thêm app mới bằng `just new-app <name>`, template tự sinh `JsonSchema` + `AppQuery::Schema`, nên `photon-mcp` tự phát hiện và điều khiển được ngay mà không phải sửa hay biên dịch lại gateway.

### 5.4 Headless one-shot

```bash
# Xoay + crop + resize cho cả thư mục, không cần X/Wayland
for f in inbox/*.png; do
  photon-image-viewer-headless-dev "$f" \
    --rotate 90 --crop 0.1,0.1,0.8,0.8 --resize 1024x1024 \
    --export "out/$(basename "${f%.png}").png"
done

# Batch có kiểm soát: chỉ ra khỏi vòng lặp ở lỗi đầu tiên
photon-image-viewer-headless-dev *.png --export-format pdf --paper a4 --stop-on-error
```

Cờ headless: `--export`, `--export-format`, `--export-quality`, `--print`, `--printer`, `--print-pdf`,
`--printers`, `--paper`, `--pdf-fit`, `--pdf-margin`, `--rotate`, `--flip-h`, `--flip-v`, `--crop`,
`--resize`, `--resample`, `--include-view-transform`, `--region-operation`, `--region-rect`,
`--region-plugin`, `--region-source-lang`, `--region-target-lang`, `--replay`, `--stop-on-error`,
`--quiet-stderr`.

Manager headless: `--io-mode`, `--replay`, `--stop-on-error`, `--quiet-stderr`.
Editor headless: `--replay`, `--no-default-doc`, `--stop-on-error`, `--quiet-stderr`.
Cả 3 đều nhận `--profile`, `--sandbox-dir`, `--instance`, `--config`.

---

## 6. Kiểm chứng

### 6.1 Cổng bắt buộc trước khi commit lớn

```bash
just check
```

Tương đương:

```bash
python3 scripts/check_deps.py                                    # ranh giới crate
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

**Chính sách theo `AGENTS.md` §2 — không bắt buộc chạy `just check` cho mọi commit.**

| Trường hợp | Mức kiểm chứng |
|---|---|
| Sửa docs / README / plans | không cần chạy gì |
| Commit trung gian, tinh chỉnh UI cục bộ | `cargo check -p <crate>` hoặc `cargo test -p <crate>` |
| Chạm ranh giới crate/dependency | `just check` (bắt buộc, vì `check_deps.py`) |
| Đổi protocol / persisted config | `just check` + build cả 3 app |
| Trước phát hành / benchmark | `just check` + đủ script verify |
| Người dùng yêu cầu | theo yêu cầu |

`rust-toolchain.toml` (`1.100.0`) và `rustfmt.toml` đã được ghim tại root workspace; `just check` **PASS 4/4** trên nhánh `main` sau đợt Editor UX (`Shape flyout`, `Object/Node Select`, Dynamic Tabbed Dock + DnD + audit-fix). Working tree sạch.

### 6.2 Script E2E

| Script | Phạm vi | Yêu cầu |
|---|---|---|
| `verify_e2e_and_bench.py` | Scenario A/B/C/D + benchmark 10 lần (startup, RSS, MCP, replay) | GUI |
| `verify_phase4_open_and_formats.py` | 21 nhóm định dạng, `strace` font/`stat`, handoff, AutoFit | GUI + `magick` |
| `verify_phase5_glow_tiled_lod.py` | Tiled LOD 512×512, panorama 20000×3000, stream 16384×16384 | GUI + GL |
| `verify_phase6_ux_reader_modes.py` | Dual/Manhwa, Color & Light, floating panel, Settings draft | GUI |
| `verify_phase7_manager.py` | Grid/List/Details, `.phth` cache, Explorer, filter | GUI |
| `verify_phase8_containers_and_streaming.py` | `.cbz`/`.zip`/`.pdf`, Tier-3 streaming, popover | GUI |
| `verify_phase9_editor.py` | Editor core, sparse tile, `.ora`, benchmark 4K/8K/16K | GUI + headless |
| `verify_editor_object_select.py` | Object Select: multi-select, align/distribute, screenshot + OCR | GUI + headless |
| `verify_viewer_ocr_translate.py` | OCR/Translate, journal checksum, virtual entry | headless + GUI |
| `verify_viewer_quick_edit_export.py` | Quick Edit stack, export/print, semantic node | headless + GUI |
| `bench_phase3_storage.py` | Ma trận tmpfs/SSD/HDD/NTFS, đếm `stat` | 4 ổ đĩa thật |

Các script GUI được bọc `scripts/verify_window_guard.py` (`debug resize` trước khi đo layout; nếu VM/WM
cố định kích thước quá nhỏ dưới `1024×680`, script tự chuyển `[manual]` skip thay vì fail giả).
`verify_phase4_open_and_formats.py` cần binary `magick` (ImageMagick).

### 6.3 Ma trận môi trường

| Môi trường | Trạng thái |
|---|---|
| KDE Plasma Wayland (`1.25×`) | ✅ PASS — GUI + benchmark (`9/9 verify_*.py` PASS) |
| X11 qua Xwayland (`1.25×`) | ✅ PASS — 3 app |
| GNOME X11/Wayland mô phỏng (`GDK_SCALE=2`) | ✅ PASS — 0 double-scaling |
| GNOME Shell thật | ⏸ Tạm ngưng kiểm (T11) |
| Windows 10/11 native GUI | ⏸ Tạm ngưng (T10/T11 — CI check 9 crate `*-{protocol,core,cli}`) |
| macOS | ❌ Chưa hỗ trợ |

### 6.4 Baseline đã kiểm chứng (`HEAD` `2543976`)

```text
just check                                        PASS (54 suites / 361 passed / 0 failed)
python3 scripts/check_deps.py                     PASS
verify_phase9_editor.py (bản dev)                 PASS 3/3 (0 idle GPU uploads, 0 divergences)
verify_*.py (đợt T1–T23 trước đó)                 9/9 PASS
```

---

## 7. Quy ước code

### 7.1 16 Luật UI (`comp-egui-kit` — chi tiết trong [`AGENTS.md`](AGENTS.md) §4)

1. `segmented_control` cho **2–3** tuỳ chọn ngang cấp; `ComboBox` khi **≥ 4** mục hoặc có `Custom…`.
2. Settings là grid 2 cột (`DEFAULT_SETTINGS_WIDTH = 620.0 pt`); mọi ô value/toggle canh **một mép phải chung**; tab Settings đồng bộ cả Tab `Plugins`.
3. Chọn màu: **một** dropdown duy nhất; `Custom…` mở `color_picker_dialog`, hiển thị `Custom #RRGGBB`.
4. Quick Actions: `dual_list_organizer_with_priority` (`Add >` / `< Remove` / `↑` `↓` / `Pin`).
5. Modal: backdrop `Order::Middle` dưới dialog `Order::Foreground`; modal con ở `Order::Tooltip`; resize chỉ qua góc dưới phải.
6. Popover Options: truyền `trigger_rect` (bấm 1 mở, bấm 2 đóng), `trailing_check: true`, các menu Options 3 app thống nhất `stay_open_ids: &[]` (tự động đóng sau khi chọn).
7. Footer dialog: `DialogFooterSpec::restore_ok_cancel_apply` → `Restore Default --- OK | Cancel | Apply` (đồng bộ `.with_enabled(can_confirm)`).
8. Mọi widget chỉ sửa `draft`; chỉ `Apply`/`OK` mới commit. `Cancel`/`Esc` không để rò giá trị; `fixed_height` ổn định giữa các tab/mode.
9. Spacing/border theo app ở §7.2; tách `id_salt` ổn định khỏi `title`, không `return` sớm giữa dialog body, trả `dialog_rect` thật cho `ui-tree`.

### 7.2 Spacing & màu theo app

| App | Model | Bất biến |
|---|---|---|
| Viewer, Manager | **Card** | gutter `>= SPACE_SM (8 pt)`, mỗi panel có border/radius riêng, `upper.bottom() + SPACE_SM <= lower.top()` |
| Editor | **Seamless IDE Dock** | `0 pt` gap, **một** divider `1 pt` dùng chung, `(upper.bottom() - lower.top()).abs() <= 0.5` |
| Floating panel | **Card** ở cả 3 app | border + radius + shadow |

Phân tầng màu: `bg_app` (nền cửa sổ, wrapper, gutter) · `bg_surface`/`bg_elevated` (card, toolbar,
status bar, dialog) · `bg_canvas` (viewport ảnh, thumbnail well).
Không dùng border thay gap; không tạo token spacing mới khi `SPACE_*` đã đủ.

### 7.3 DPI & font

- Bất biến: `effective_zoom_factor == user_ui_scale`; trên X11/Windows `os_text_scale == 1.0`.
- **Không** nhân `native_pixels_per_point` / `GDK_SCALE` vào `ctx.set_zoom_factor`.
- Không tích luỹ `Style.text_styles` qua từng frame.
- Font: mặc định chỉ nhúng `NotoSans-Regular.ttf` (0 lượt mở font hệ thống). Muốn thêm phải đi qua
  `FontChoice::CustomFontFiles`.

### 7.4 Trước khi commit

```bash
cargo fmt --all
cargo check -p <crate vừa sửa>
# nếu chạm ranh giới/phát hành:
just check
```

Commit message theo Conventional Commits — tiền tố scope hay dùng: `feat(viewer,ui)`, `fix(editor)`,
`docs:`, `perf(browser)`, `refactor(l2)`.

---

## 8. Phiên bản, phát hành & CI

### 8.1 Sau mỗi phase

```bash
python3 scripts/bump_version.py        # 0.1.7-dev -> 0.1.8-dev
python3 scripts/archive_walkthrough.py # xoay phase cũ sang docs/archive/
```

Rồi: cập nhật `README.md` + `docs/{ARCHITECTURE,CLI,CONFIG,COMPONENTS,STATE,TEST-REPORT,WALKTHROUGH,HANDOFF}.md`
→ commit → push `main`.

Quy tắc version: `0.<minor>.<patch>-<stage>`, `minor ∈ 1..=9`, `patch ∈ 0..=9`,
`stage ∈ {dev, alpha, beta}`. Chuyển bậc: `0.1.9-dev → 0.2.0-dev`, `0.9.9-dev → 0.1.0-alpha`.
**Không bao giờ** tự nhảy `1.0.0`. Kiểm bằng `python3 scripts/bump_version.py --self-test` (13 kịch bản).

### 8.2 CI (`.github/workflows/ci.yml`)

**`linux-check`** (`ubuntu-24.04`)

1. `python3 scripts/check_deps.py`
2. `cargo fmt --all -- --check`
3. `cargo clippy --locked --workspace --all-targets -- -D warnings`
4. `cargo test --locked --workspace`
5. `python3 scripts/app.py build all --role headless`
6. Smoke CLI offline: `formats`, `config init`, `config validate` cho cả 3 app trong sandbox

**`windows-core-cli-check`** (`windows-latest`)

- `cargo check` + `cargo test` cho 9 crate `{viewer,manager,editor}-{protocol,core,cli}`.
- `*-{host,gui,headless}` chờ `fw_ipc::server` hỗ trợ `not(unix)` (nợ T10).

### 8.3 Bản dev vs Prod

| Kênh | Binary | Profile | Config | Icon |
|---|---|---|---|---|
| Prod | `photon-image-viewer` | `prod` | `~/.config/photon-image-viewer/` | icon thường |
| Dev | `photon-image-viewer-dev` | `dev` | `~/.config/photon-image-viewer-dev/` | nhãn `DEV` |
| Sandbox | `target/debug/photon-image-viewer --sandbox-dir` | `sandbox` | `<sandbox>/…` | — |

Kiểm chứng hàng ngày dùng bản **dev**; chỉ build `--release` khi phát hành/benchmark.

---

## 9. Bản đồ tài liệu

| Tệp | Đối tượng | Nội dung |
|---|---|---|
| `README.md` | người dùng | cài đặt, tính năng, phím tắt, khắc phục sự cố |
| `README.dev.md` | dev, agent | tệp này — kiến trúc, wrapper, automation, kiểm chứng |
| `AGENTS.md` | agent | luật phát triển, ranh giới crate, 16 luật UI |
| `docs/HANDOFF.md` | agent | trạng thái phiên, việc đang dở, quyết định |
| `docs/ARCHITECTURE.md` | dev | kiến trúc 3 tầng chi tiết |
| `docs/CLI.md` | dev, người dùng nâng cao | đặc tả CLI + MCP đầy đủ |
| `docs/CONFIG.md` | dev, người dùng nâng cao | mọi khoá `config.json`, đường dẫn, biến môi trường |
| `docs/COMPONENTS.md` | dev | API L2 từng module |
| `docs/STATE.md` | dev | tính năng đã làm / đã kiểm / hoãn |
| `docs/TEST-REPORT.md` | dev | số liệu kiểm thử & benchmark |
| `docs/WALKTHROUGH.md` | dev | nhật ký từng phase (**chỉ giữ ≤ 2 phase**, còn lại ở `docs/archive/`) |
| `docs/plans/` | dev | kế hoạch, backlog, nợ kỹ thuật |
| `crates/framework/AGENTS.md` · `crates/components/AGENTS.md` · `crates/apps/*/AGENTS.md` | agent | luật riêng từng tầng/app |
| `.agents/skills/<app>-engineer/SKILL.md` | agent | KPI hiệu năng + checklist kiểm chứng theo app |
