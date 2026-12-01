# Trạng thái Dự án — Photon Image Suite (`STATE.md`)

- **Phiên bản**: `0.1.7-dev` (`main` @ `9603a72`, 2026-12-01)
- **Mô hình repo**: monorepo 3 tầng trong **một** workspace — L1 `crates/framework/fw-*` (8 crate),
  L2 `crates/components/comp-*` (5 crate), L3 `crates/apps/image-{viewer,manager,editor}` (18 crate).
  L1/L2 nối bằng `path` dependency; việc tách sang repo `photon-framework` **chưa thực hiện**.
- **Nguồn sự thật cho số liệu**: `cargo test --workspace` → **283 passed / 0 failed** (2026-12-01);
  `cargo clippy --workspace --all-targets -- -D warnings` → 0 warning (đã sửa `unused_imports` ở
  `manager-gui`); `cargo fmt --all -- --check` còn đỏ do nợ có sẵn (**T14**).

---

## 1. Trạng thái theo ứng dụng

### 1.1 Photon Viewer — `crates/apps/image-viewer/*`

| Hạng mục | Trạng thái |
|---|---|
| Kiến trúc 6 crate, ranh giới `0%` GUI ở protocol/core/host/headless, `0%` decoder ở cli | ✅ Implemented & Verified (`check_deps.py`) |
| Zero-wait single-file open + `VolumeIoGate` + quét nền `0` eager `stat()` | ✅ Verified (strace, ma trận 4 ổ đĩa) |
| 3 chế độ decode: `SingleTexture` / `TiledLod` 512×512 / `StreamedOverview` `O(width)` | ✅ Verified (panorama 20000×3000, stream 16384×16384) |
| Đa định dạng: **21 nhóm / 61 đuôi / 48 MIME**; HEIC lazy `dlopen`, AVIF/JXL/SVG/PSD/RAW | ✅ Verified |
| Container `.cbz` / `.zip` / `.pdf` qua `VirtualEntryRef` | ✅ Verified |
| Filmstrip ảo hoá `O(visible)`, mặc định OFF, huỷ VRAM khi ẩn | ✅ Verified |
| Reader: `Single` / `Dual` (manga RTL–LTR, tách bìa) / `Vertical` (manhwa fit auto/width/original) | ✅ Verified |
| Color & Light (panel `A`) | ✅ Preview verified — **chưa nướng màu vào export** (nợ T2) |
| Info + Inspector là hai panel độc lập, dock/floating | ✅ Verified |
| Quick Actions **32 mục** (`ViewerQuickActionId::ALL`) + `Spring` + `pinned` (ưu tiên giữ khi toolbar hẹp) + nhóm `ZoomGroup`/`ActionGroup`/`NavGroup`/`ViewModeGroup`; cỡ icon 20–256 pt | ✅ Verified (mặc định 24 pt) |
| Settings footer `Restore Default --- OK \| Cancel \| Apply` + staged draft | ✅ Verified |
| Quick Edit (`Q`): Transform / Crop / Resize + binder 2-trong-3 + 9 ratio preset + LoRA 1024/768 | ✅ Verified (`verify_viewer_quick_edit_export.py` — xem nợ T1) |
| Export (14 định dạng + PDF) / Print CUPS | ✅ Verified ở core/CLI; GUI `[manual]` (nợ T1) |
| OCR & Translate region plugin (Phase A–J + O) | ✅ Verified (headless + GUI lazy discovery), Phase K/L/N **chưa** (nợ T6) |
| Toolbar HUD Phase 1 (cỡ icon + Spring) | ✅ Partial — `Bottom`/`HUD`, `ToolbarConfig`, `hud_*` **chưa** (nợ T5) |
| Wayland `xdg_activation_v1` / gom `window_focus` lên L2 | ❌ Chưa (nợ T4) — `window_focus.rs` còn trùng trong viewer + manager GUI |

### 1.2 Photon Manager — `crates/apps/image-manager/*`

| Hạng mục | Trạng thái |
|---|---|
| Refactor từ `image-browser` → `image-manager` (`manager-*`, `photon-image-manager*`) | ✅ Verified |
| 3 chế độ xem `Grid` / `List` / `Details`, `O(visible)` | ✅ Verified |
| Thumbnail cache QOI `.phth` trên đĩa (atomic, cắt trần) | ✅ Verified |
| Quick Access, Explorer từ `/`, filter `Ctrl+F`, reveal file | ✅ Verified |
| Preview / Info & Inspector (dock + floating resize đa cạnh) | ✅ Verified |
| Thao tác tệp: Copy/Paste/Copy To/Move To/Rename/Duplicate/Trash/Delete | ✅ Verified |
| Settings + staged draft + Companion Apps | ✅ Verified |
| Batch & Plugins | ❌ Deferred có chủ đích (nợ T8) — phụ thuộc T9 |

### 1.3 Photon Editor — `crates/apps/image-editor/*`

| Hạng mục | Trạng thái |
|---|---|
| Phase 9A–9E: đa tài liệu dạng tab | ✅ Verified |
| `256×256` sparse CoW `TiledSurface` / `TiledMask`; layer trống trên 16K×16K = **0 tile** | ✅ Verified |
| 7 chế độ hoà trộn W3C Straight-RGBA8 | ✅ Verified (pixel-exact) |
| Mask liên kết / ngắt liên kết, clipping chain | ✅ Verified |
| Undo/Redo `TilePixelDelta` + `gesture_id` | ✅ Verified |
| `CompositorWorker` + `CpuCompositeCache` + GPU tile 512×512 guard 1 px, `0` idle upload | ✅ Verified |
| `.ora` round-trip đầy đủ, `.psd` layer-stack import | ✅ Verified |
| Save / Save As / Export an toàn (`.tmp` + `.bak`, chặn silent flatten & ghi đè nguồn) | ✅ Verified |
| Clipboard: Copy Layer / Copy Merged / Cut / Paste + context menu + `Paste Options` | ✅ Verified |
| Panel nhiều tab (`Layers` / `History` / `<Tool> Options`), Seamless IDE Dock | ✅ Verified |
| Tool hoạt động: **`Move` · `Hand` · `Zoom`** | ✅ Verified |
| Tool `SelectRect` / `Crop` / `Brush` / `Eraser` / `Gradient` / `Eyedropper` / `Text` / `Shape` | ❌ Disabled, tooltip “Post-Phase 9” (nợ T7) |

---

## 2. Trạng thái theo tầng nền tảng

| Hạng mục | Trạng thái |
|---|---|
| **L1** `fw-*` (8 crate): protocol, storage, runtime, observe, ipc, cli, shell, automation | ✅ Verified, `0%` GUI/decoder |
| **L2** `comp-*` (5 crate): image, dir-scan, open, egui-viewport, egui-kit | ✅ Verified |
| Cô lập `(app_id, profile, instance)`; Prod + Dev chạy song song | ✅ Verified |
| IPC unix socket (Windows named pipe **chưa** — nợ T10), giới hạn khung NDJSON 1 MiB, socket `0o600` | ✅ (Linux) / ❌ (Windows) |
| Journal JSONL + replay `0 divergence` | ✅ Verified |
| Scenario engine `fw-automation` (6 loại bước) | ✅ Verified |
| MCP JSON-RPC 2.0 stdio, protocol `2024-11-05` — Viewer 16 / Manager 9 / Editor 7 tool | ✅ Verified |
| DPI chống double-scaling (GNOME/KDE/Windows) | ✅ Verified KDE Wayland 1.25×, X11 Xwayland, GNOME sim `GDK_SCALE=2` |
| Font: chỉ nhúng `NotoSans-Regular.ttf`, `0` lượt mở font hệ thống | ✅ Verified (strace) |
| L1 Child Process Supervisor + flow control | ❌ Deferred (nợ T9) |
| Windows `*-{host,gui,headless}` | ❌ Chưa (nợ T10) |

---

## 3. Giới hạn đã ghi nhận (trung thực)

1. **Môi trường đã kiểm chứng**: KDE Plasma Wayland (`1.25×`), X11 qua Xwayland (`1.25×`, 3 app),
   GNOME X11/Wayland **mô phỏng** (`GDK_SCALE=2`). **GNOME Shell thật**, **Windows 10/11 native GUI**
   và **macOS** chưa chạy trực tiếp.
2. **CI Windows** chỉ `cargo check`/`cargo test` 9 crate `*-{protocol,core,cli}`; `*-{host,gui,headless}`
   chờ transport `not(unix)` của `fw-ipc::server`.
3. **Script verify GUI** cần cửa sổ đủ lớn; trên VM bị WM thu về ~`529×414` một số script fail do
   toolbar overflow/auto-hide — là **giới hạn môi trường**, không phải hồi quy.
4. **`verify_phase4_open_and_formats.py`** cần binary `magick` (ImageMagick).
5. **Định dạng nén khối vượt `ram_budget_mib`** (WebP/AVIF/JXL/EXR) trả lỗi có cấu trúc
   `RamBudgetExceeded` thay vì âm thầm downscale.
6. **Color & Light** chỉ ảnh hưởng hiển thị, không nằm trong tệp xuất (nợ T2).
7. **Editor** chỉ có 3 tool hoạt động (nợ T7).
8. **Session policy 2026-11-30**: agent **không tự kiểm GUI**; mọi kiểm chứng giao diện do người
   dùng thực hiện và được đánh dấu `[manual]`.

---

## 4. Tài liệu liên quan

| Tệp | Nội dung |
|---|---|
| [`plans/technical-debt-and-remaining-work.md`](plans/technical-debt-and-remaining-work.md) | Backlog T1–T14 có ưu tiên, ước lượng, tiêu chí nghiệm thu |
| [`HANDOFF.md`](HANDOFF.md) | Trạng thái phiên làm việc & việc đang dở |
| [`TEST-REPORT.md`](TEST-REPORT.md) | Số liệu kiểm thử & benchmark |
| [`WALKTHROUGH.md`](WALKTHROUGH.md) | Nhật ký theo phase (phase cũ ở `archive/`) |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) · [`CLI.md`](CLI.md) · [`CONFIG.md`](CONFIG.md) · [`COMPONENTS.md`](COMPONENTS.md) | Tham chiếu kỹ thuật |
