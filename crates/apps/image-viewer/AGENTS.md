# Image Viewer App Agent — `crates/apps/image-viewer/` (`photon-image-viewer`)

> Áp dụng kế thừa toàn bộ luật chung tại [`../../../AGENTS.md`](../../../AGENTS.md). Đây là bộ yêu cầu hiệu năng và kiến trúc chuyên biệt cho ứng dụng **Photon Viewer**.

## Mục tiêu & KPI Tối cao của Image Viewer

1. **Khởi động Cực nhanh (`Startup Latency & Peak RSS`)**:
   - Đảm bảo kiến trúc khởi động gọn nhẹ để khi build `--release` (khi được yêu cầu phát hành/benchmark tối ưu) đạt ngưỡng dẫn đầu: `core_ready < 4 ms`, `content_ready < 6 ms`, `gui_frame_ready < 75 ms`, `Peak RSS` tối thiểu; trong quá trình phát triển hàng ngày luôn ưu tiên kiểm chứng nhanh trên bản `dev` (`target/debug`).
   - **Không quét OS font cache** khi khởi động (`FontManager::new(false)`, 1 font `Noto Sans` nhúng sẵn).
   - **Không liên kết sớm (`link-time`) thư viện codec nặng** (`libheif`, `ffmpeg`... chỉ load lười `dlopen` khi thực sự mở tệp cần tới).
   - **Single-instance IPC handoff (`open-or-forward`)**: Khi đã có cửa sổ chạy, mở tệp từ File Manager phải chuyển tiếp qua socket trong `< 5 ms` thay vì khởi chạy thêm process OpenGL nặng nề (trừ khi truyền `--new-window`).
   - Nếu có tệp `config.json` riêng (`~/.config/photon-image-viewer[-dev]/config.json`), đọc 1 lần lúc boot, không I/O thừa mỗi frame.

2. **Mở File Tức Thì (`Zero-Wait`) & Chống Nghẽn I/O**:
   - Mở 1 ảnh: giải mã & render ảnh chính trên **Foreground priority slot** trước tiên, **tuyệt đối không chờ** quét thư mục cha.
   - Quét thư mục anh em chạy nền qua `comp-dir-scan` với **`0` lời gọi `stat()` lên tệp chưa mở**.
   - Tuân thủ `VolumeIoGate`: phân biệt `Fast` (`tmpfs`/`SSD`) và `Conservative` (`HDD ROTA=1`/`NTFS`/`FUSE`/`Network`), chặn/hoãn tác vụ nền ngay khi Foreground đang đọc ảnh chính.

3. **Xử lý & Hiển thị Ảnh Lớn / Zoom & Pan Mượt (`eframe` + `Glow`)**:
   - **Repaint-on-Demand**: Đạt **`0%` CPU/GPU khi cửa sổ idle** (tuyệt đối không `request_repaint()` vô điều kiện mỗi frame).
   - Giữ **1 texture đơn** cho ảnh thông thường (`TextureFilter::Linear` + hardware mipmap khi cần); với ảnh khổng lồ vượt ngưỡng VRAM/GPU max texture (kế hoạch Tiled/LOD Phase 5), tách tile & multi-resolution LOD, chỉ upload tile trong vùng nhìn (`viewport-aware`) với ngân sách GPU/RAM có trần.
   - Thanh Filmstrip mặc định **OFF** (`0 B` RAM/VRAM khi ẩn), ảo hóa `O(visible)` qua `ScrollArea::show_viewport`, giới hạn RAM LRU / GPU LRU (`<= 3` texture uploads/frame) và giải phóng ngay `100%` VRAM khi ẩn strip.
   - Thoát sạch và nhanh (`quit_to_exit < 100 ms`), huỷ tức thì mọi worker scan/thumbnail qua `AtomicBool` + generation token khi người dùng bấm `Next`/`Prev` hoặc đóng cửa sổ.

4. **Phạm vi Rõ ràng (Không Biến Tướng Viewer)**:
   - Hỗ trợ xem trực tiếp archive `.cbz`/`.zip` và `.pdf` (`VirtualEntryRef` qua `comp-open` + `comp-image::container`), nhưng chặn an toàn các thao tác sửa/xoá từng trang đơn bên trong container.
   - Không nhồi tính năng quản lý thư viện đệ quy/album/DB của `image-manager` hay stack chỉnh sửa ảnh nặng của `image-editor` vào Viewer.
   - Bảo toàn 100% tính độc lập của `viewer-headless` (`0%` GUI) và `viewer-cli` (`0%` GUI, `0%` decoder, `0%` `fw-runtime`).

## Spacing & Border Model — Card / Dashboard (bắt buộc cho Viewer)

> Chi tiết primitive/style nằm ở `photon-framework/crates/components/AGENTS.md`. Mục này chỉ ghi phần áp dụng cho Viewer.

1. **CardTransparent, không Seamless**: mỗi panel trong sidebar là một card độc lập dùng `SidebarDockStyle::CardTransparent` (`sidebar_container_side_styled` + `sidebar_splitter_styled`) — wrapper/gutter trong suốt để đồng nhất với nền viewport (`clear_color` / `viewport_bg`), không tô nền riêng cho wrapper sidebar; giữa hai panel độc lập luôn có gutter `>= DesignTokens::SPACE_SM` (`8pt`). Không tile sát, không collapse border.
2. **Bất biến**: `lower.top() >= upper.bottom() + SPACE_SM`; content `>= border + padding`. Splitter nằm trong gutter, pill + hit area, **không** đè lên border card.
3. **Padding chỉ ở trong**: `SPACE_SM` là padding nội bộ card/panel; không nới padding để giả lập gap, không tăng stroke để "tách" hai card.
4. **Inset tính đúng một lần**: `sidebar_container` kiểu overlay toàn cửa sổ truyền `top_inset`/`bot_inset` (top bar + status bar) **một lần**; panel nằm trong vùng central thì truyền `0`.
5. **Floating = Card**: floating panel giữ border/radius/shadow; spring (nếu có) chỉ hấp thụ dư trong body, không thay panel gap.
6. **Ngoại lệ liền khối có chủ đích**: `segmented_control`, tab strip, toolbar separator nội bộ — không áp gap.
7. **Kiểm chứng**: `just check`, `verify_phase6_ux_reader_modes.py`, screenshot Dark/Light + `ui-tree` rect ở DPI `1.25×`.

## Quy trình Kiểm chứng Bắt buộc cho Image Viewer

1. `just check`
2. `just build viewer --with-headless` + `just install-dev viewer` *(chỉ build/kiểm tra `--release` khi được người dùng yêu cầu)*
3. Đối chiếu trên bản `dev` (hoặc `--release` nếu được yêu cầu):
   - `python3 scripts/verify_e2e_and_bench.py` (Startup latency, Peak RSS, binary sizes, MCP tools, Replay 0 divergences)
   - `python3 scripts/verify_phase6_ux_reader_modes.py` (Floating Panels, Color & Light, Dual RTL/LTR, Manhwa Strip, Settings staged draft)
   - `python3 scripts/verify_phase8_containers_and_streaming.py` (`.cbz`/`.zip`/`.pdf`, non-PNG Tier-3 streaming, `Appearance & Settings` popover, 32-viewer Quick Action ids = 24 leaf actions + 4 group headers + `Separator`/`Spring` + Pin)
   - (Khi sửa format/LOD/scanner/cache): `verify_phase4_open_and_formats.py`, `verify_phase5_glow_tiled_lod.py`, `bench_phase3_storage.py`

**Thao tác tay**: mục kiểm chứng cần resize / gỡ maximize / đổi theme bằng tay trên WM → **dừng, nhờ người dùng** thực hiện rồi kiểm chứng lại; không tự dựng workaround (Xvfb, DBus/WM script, vá `config.json` người dùng). Ghi `[auto]` / `[manual]` cho từng mục; `[manual]` chưa chạy thì ghi "chưa kiểm chứng + lý do", không tuyên bố đạt.
