# Nhật ký Triển khai Dự án (`WALKTHROUGH.md`)

Tài liệu tóm tắt các kết quả kiến trúc và kiểm chứng qua từng giai đoạn của workspace `photon` (Photon Image Suite).
*(Khi tệp vượt ngưỡng dòng/dung lượng và có trên 2 phase, chạy `python3 scripts/archive_walkthrough.py` để tự động chuyển các phase cũ sang `docs/archive/walkthrough-archive.md`.)*

- Lịch sử các phase trước đã được lưu trữ tại: [docs/archive/walkthrough-archive.md](archive/walkthrough-archive.md)

## Phase 10.2 — Editor Panel nhiều tab & sidebar full-height (`0.1.7-dev`)

- **Mục tiêu**: Cho phép một panel right sidebar mang nhiều tab trên title, chuyển Tool Options thành panel tab `<Tên công cụ> Options` đứng chung `History`, và chỉnh sidebar ưu tiên mở rộng hết chiều cao, không tự float.
- **Kết quả chính**:
  - **`comp-egui-kit::sidebar` (L2)**: `SidebarPanelTab` + `SidebarPanelSpec::tabs` + `sidebar_panel_tabbed` / `floating_panel_tabbed`; tab hover + gạch chân accent, `active_tab` tự kẹp, `tab_rects` trong `SidebarPanelOutcome` cho automation; close/pin/float/collapse/kéo title giữ nguyên (`31/31` unit tests).
  - **Editor**: Bỏ Tool Options bar dưới document tabs; right dock gom tab động **`Move Options` / `Hand Options` / ... + `History`** (nội dung dời sang `right_panels.rs`), persist `active_utility_tab` tương thích `ui_state.json` cũ. Chiều cao panel tính từ dock thật nên 2 panel chia đều & lấp đầy dock; floating cũ được hạ về dock khi nạp, floating chỉ còn là thao tác chủ động qua nút header.
  - **Kiểm chứng**: GUI thật XWayland `1.25×` qua IPC `debug screenshot`/`ui-tree`/`ui-action`: click tab History đổi body, chọn Hand đổi nhãn `Hand Options`, full-height ở 1920×988 và 1024×620, Dark + Light; `just check` PASS cả `photon-framework` và `photon`, `Cargo.lock` pin `photon-framework#ee90e2b`.

## Phase 10.3 — Command Wrappers, Window Resize/Wake-Up/Restore & Docs Normalization (`0.1.7-dev`)

- **Mục tiêu**: Bổ sung bộ command wrapper (`new-app`, `build`, `test`, `run`, `dev`, `check`), nối các lệnh `debug resize` / `debug wake-up` / `debug restore` / `debug unmaximize` + MCP tools trên nền `WindowCommandController` của `photon-framework`, chuẩn hóa tài liệu `docs/` và thu gọn `WALKTHROUGH.md`.
- **Kết quả chính**:
  - **Command Wrappers (`scripts/app.py`, `scripts/check_deps.py`, `justfile`)**: Tự động nhận diện app L3 mới trong `crates/apps/*`, thêm `just new-app <name>`, `just test`, `just run`, `just dev`, giữ nguyên `install` / `install-dev` / `relink-dev`.
  - **Window Control (`viewer`, `manager`, `editor` CLI + GUI)**: Thêm `debug resize` (hỗ trợ `px`/`pt`, tự gỡ Maximize/Fullscreen trên Wayland trước khi đổi cỡ và xác nhận hội tụ), `debug wake-up`, `debug restore`, `debug unmaximize`, MCP tools `*_resize_window` / `*_window_control`, và alias `window-root` qua `PerformAction`.
  - **Chuẩn hóa Giao diện (9 UI Rules + Quy ước màu 3 tầng & Spacing/Border Model)**: Editor right dock chuyển sang **Seamless IDE Dock** (`SidebarDockStyle::Seamless` + `PanelChrome::Seamless` + `sidebar_seamless_splitter` overlay, `0pt` gap, single `1pt` divider, bỏ outer sidebar scrollbar khi bung panel + header `30pt`, `layer_controls_reserve` giữ controls `>= 8pt` trên đáy panel, `Layers` & `History` full-width rows, floating vẫn giữ `Card`), top menu/doc-tabs/status bar dùng hairline liền mạch + attached tabs; `labeled_scrubber` `< [num] >` đồng đều `22pt`; Manager `Explorer` full-height `sidebar_spring`, empty-folder wrapper full-height giữ inset `>= 12pt`, root `clear_color = bg_app` + wrapper `CentralPanel` & sidebar `CardTransparent` đồng màu `bg_app` (`#141619`/`#f3f4f6`), chỉ khối chức năng giữ `bg_surface`; Viewer & Manager bảo toàn **Card Model** (`>= 8pt` gutter); kiểm chứng Dark/Light ở `1920×988` & `1200×775` (DPI `1.25×`), `Cargo.lock` khóa `photon-framework#e898bae`.
  - **Docs & Archive**: Chuẩn hóa `README.md`, `AGENTS.md`, `docs/{ARCHITECTURE,CLI,STATE,HANDOFF,TEST-REPORT}.md`, xoay vòng lịch sử cũ vào `docs/archive/walkthrough-archive.md`.
