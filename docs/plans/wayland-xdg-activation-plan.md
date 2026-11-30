# Implementation Plan: Wayland Window-to-Window Activation (`xdg_activation_v1`)

> **Mục tiêu**: Cho phép một cửa sổ Photon đang focus (**Manager**, **Viewer**, **Editor**) bật và chuyển focus sang cửa sổ Photon khác (mở mới hoặc đã chạy sẵn qua `open-or-forward` IPC) trên Wayland bằng cơ chế `xdg_activation_v1` chuẩn, đồng thời gom logic `WindowFocusHelper` bị trùng lặp về L2 (`comp-egui-kit`).

---

## 1. Bối cảnh & Phân tích Kiến trúc

### 1.1 Cơ chế Wayland (`xdg_activation_v1`)
Wayland chặn các ứng dụng tự gọi `focus_window()` / `set_minimized(false)` từ nền để tránh focus stealing. Tuy nhiên, **một cửa sổ đang focus được phép cấp quyền focus cho cửa sổ khác** theo quy trình 2 bước:
1. **Bên gọi (Source — đang focus)**: Gọi `xdg_activation_v1.get_activation_token()`, gắn `set_surface(source_wl_surface)` (và `set_app_id` nếu có), gọi `commit()`, chờ sự kiện `xdg_activation_token_v1.done(token)`.
2. **Bên nhận (Target)**: Nhận `token` qua biến môi trường `XDG_ACTIVATION_TOKEN` (khi spawn mới hoặc chuyển tiếp qua IPC `open-or-forward` / `ActivateWindow`), rồi gọi `xdg_activation_v1.activate(token, target_wl_surface)`.

### 1.2 Hiện trạng trong `photon` & `photon-framework`
- **Đã có phía nhận (`activate`) ở Viewer & Manager (nhưng bị trùng lặp)**:
  - `crates/apps/image-viewer/gui/src/window_focus.rs` và `crates/apps/image-manager/gui/src/window_focus.rs` chứa code gần như giống hệt nhau (`WindowFocusHelper`, `WaylandActivator`, `PendingActivationTokenSlot`).
- **Thiếu phía nhận (`activate`) ở Editor**:
  - `image-editor/protocol`, `host`, `core` đã hỗ trợ `EditorCommand::ActivateWindow { activation_token }`, nhưng `crates/apps/image-editor/gui/src/main.rs` trong `focus_hook` hiện đang bỏ qua `_token` và chưa dùng `WindowFocusHelper`.
- **Thiếu phía xin cấp token (`get_activation_token`) ở cả 3 app**:
  - `comp_egui_kit::launch_companion_app` (`photon-framework/crates/components/comp-egui-kit/src/dialogs/system.rs`) chưa nhận/truyền `XDG_ACTIVATION_TOKEN` vào `Command::env(...)`, và chưa app nào xin token từ `wl_surface` đang focus trước khi gọi companion app (`Manager -> Viewer/Editor`, `Viewer -> BackToManager/Editor`, `Editor -> Viewer/Manager`).

### 1.3 Phân bổ trách nhiệm L1 / L2 / L3 (Tối ưu & Đúng ranh giới)
| Tầng | Crate | Trách nhiệm | Lý do |
|---|---|---|---|
| **L1** | `fw-automation`, `fw-shell` | Không chứa code Wayland/GUI; giữ `activation_token: Option<String>` thuần metadata | Tuân thủ `0%` GUI ở L1 (`check_deps.py`) |
| **L2** | `comp-egui-kit` (`photon-framework`) | Sở hữu `WindowFocusHelper`, `WaylandActivation` (cả **mint token** & **activate token**), và truyền `XDG_ACTIVATION_TOKEN` trong `launch_companion_app` | Loại bỏ trùng lặp Viewer/Manager, dùng chung cho Editor; chỉ dùng `raw-window-handle` + `wayland-client` trên `cfg(unix)`, **không kéo `eframe`/`winit`** vào `comp-egui-kit` |
| **L3** | `image-{viewer,manager,editor}/gui` | Gọi `focus_helper.request_activation_token(...)` khi cửa sổ đang focus trước lúc gọi companion app; dùng `WindowFocusHelper` khi nhận `ActivateWindow` | Giữ L3 mỏng, chỉ nối `frame.winit_window()` với L2 |

---

## 2. Lưu ý Kỹ thuật Quan trọng khi Triển khai

1. **Không tạo lại `Connection` mỗi lần click**:
   - `WaylandActivator` (đổi tên thành `WaylandActivation` cho rõ nghĩa cả 2 chiều) nên được khởi tạo **lazy 1 lần** cho mỗi cửa sổ và cache trong `WindowFocusHelper`, tái sử dụng `Connection`, `XdgActivationV1`, `WlSurface`, và `EventQueue` cho cả `activate(token)` lẫn `request_token(app_id)`.
2. **Xử lý `xdg_activation_token_v1` event**:
   - Cần implement `Dispatch<XdgActivationTokenV1, ()>` trong `wayland_impl` để bắt `xdg_activation_token_v1::Event::Done { token }`, lưu vào state, rồi `token_proxy.destroy()` sau khi `roundtrip` hoàn tất.
   - Chỉ gọi `request_token` khi cửa sổ nguồn thực sự đang focus (`ctx.input(|i| i.focused)` hoặc kiểm tra trạng thái focus của app) để tránh roundtrip thừa khi không cần thiết.
3. **Giới hạn `wl_seat` / `serial` của `winit` 0.30**:
   - `winit` 0.30 không public `wl_seat` và input `serial` cuối cùng qua `raw-window-handle`.
   - Khi gọi `get_activation_token()`, bắt buộc gọi `set_surface(&self.wl_surface)` (và có thể kèm `set_app_id`). Trên **KDE Plasma KWin**, `set_surface` với surface đang focus thường đủ để compositor cấp token hợp lệ; trên một số compositor chặt hơn (như GNOME Mutter), nếu thiếu `set_serial` compositor có thể chỉ bật *demands-attention*. Cần ghi nhận rõ hành vi thực tế khi kiểm chứng trên KDE Plasma Wayland.
4. **Kiểm tra `check_deps.py` & `eframe` dependency**:
   - `comp-egui-kit` chỉ thêm `raw-window-handle = "0.6"` và `wayland-client`/`wayland-protocols` (trong `cfg(unix)`). Không thêm `eframe` hay `winit`.
   - L3 `*-protocol`, `*-core`, `*-host`, `*-headless`, `*-cli` **không** phụ thuộc `comp-egui-kit`, nên `scripts/check_deps.py` sẽ tiếp tục pass `100%`.
5. **X11 / Windows fallback**:
   - Trên X11/Windows (khi `WaylandActivation` là `None`), `request_activation_token` trả về `None` (no-op); `restore_and_focus` vẫn giữ hành vi `ViewportCommand::{Visible(true), Minimized(false), Focus}` + `RequestUserAttention(Critical)` + `winit` native methods (hoặc nhận trait `HasDisplayHandle + HasWindowHandle` + closure/viewport commands).

---

## 3. Kế hoạch Thay đổi Chi tiết

### Bước 1: `photon-framework` (L2 — `comp-egui-kit`)

1. **`photon-framework/Cargo.toml` & `crates/components/comp-egui-kit/Cargo.toml`**:
   - Thêm workspace deps (nếu chưa có): `raw-window-handle`, `wayland-client = "0.31"`, `wayland-protocols = { version = "0.32", default-features = false, features = ["client", "staging"] }`.
   - Trong `comp-egui-kit/Cargo.toml`:
     - `[dependencies]`: `raw-window-handle = { workspace = true }`
     - `[target.'cfg(all(unix, not(any(target_os = "macos", target_os = "android", target_os = "ios", target_os = "redox"))))'.dependencies]`: `wayland-client`, `wayland-protocols`.

2. **`crates/components/comp-egui-kit/src/window_focus.rs` [NEW]** (export `pub mod window_focus;` trong `lib.rs`):
   - Di chuyển `WindowFocusHelper` và `PendingActivationTokenSlot` từ `image-viewer/gui/src/window_focus.rs` sang đây.
   - Tổng quát hoá signature của `restore_and_focus` để không phụ thuộc `eframe::Frame` hay `winit::window::Window`:
     ```rust
     pub fn restore_and_focus<W>(
         &mut self,
         ctx: &egui::Context,
         win: Option<&W>,
         activation_token: Option<String>,
     ) where
         W: raw_window_handle::HasDisplayHandle + raw_window_handle::HasWindowHandle + ?Sized,
     ```
     (Lưu ý: nếu L3 vẫn cần gọi `win.set_visible(true)` / `win.set_minimized(false)` / `win.focus_window()` trực tiếp trên `winit::window::Window` trước khi gọi `restore_and_focus` ngoài `ViewportCommand`, giữ nguyên 3 dòng đó ở L3 hoặc kiểm tra xem `ViewportCommand` đã đủ chưa).
   - Bổ sung method xin token:
     ```rust
     pub fn request_activation_token<W>(
         &mut self,
         win: Option<&W>,
         app_id: Option<&str>,
     ) -> Option<String>
     where
         W: raw_window_handle::HasDisplayHandle + raw_window_handle::HasWindowHandle + ?Sized,
     ```
     - Lazy-init `WaylandActivation::try_from_window(win)` (dùng chung cache với `restore_and_focus`).
     - Gọi `activator.request_token(app_id)` để lấy `Option<String>`.
   - Viết unit test kiểm tra `sync_attention_state` / `PendingActivationTokenSlot` và `request_activation_token(None, None) == None`.

3. **`crates/components/comp-egui-kit/src/dialogs/system.rs` [MODIFY]**:
   - Thêm hàm `launch_companion_app_with_activation(spec: &CompanionAppLaunchSpec<'_>, target: Option<&Path>, activation_token: Option<&str>) -> Result<(), String>` (giữ `launch_companion_app` gọi lại hàm mới với `None` để không phá caller hiện hữu nếu có).
   - Trong `BuiltInSibling` và `Custom` (và `SystemDefault` qua env của `Command` nếu phù hợp): nếu `activation_token` khác rỗng, gắn `cmd.env("XDG_ACTIVATION_TOKEN", token)`.
   - Viết unit test cho helper gắn env (hoặc cấu hình command).

4. **Kiểm chứng `photon-framework`**:
   - Chạy `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

---

### Bước 2: `photon` (L3 — `image-viewer`, `image-manager`, `image-editor`)

> Bật tạm `[patch."https://github.com/tienv2i/photon-framework.git"]` trong `.cargo/config.toml` khi phát triển song song.

1. **Dọn trùng lặp ở `image-viewer/gui` & `image-manager/gui`**:
   - Xoá `crates/apps/image-viewer/gui/src/window_focus.rs` và `crates/apps/image-manager/gui/src/window_focus.rs`.
   - Dùng `comp_egui_kit::window_focus::{PendingActivationTokenSlot, WindowFocusHelper}` trong `main.rs` của cả 2 app.
   - Kiểm tra bằng `rg` xem `wayland-client`, `wayland-protocols`, `raw-window-handle` còn được dùng ở file nào khác trong `image-viewer/gui` và `image-manager/gui` không; nếu không, gỡ khỏi `Cargo.toml` của 2 crate đó.

2. **Nối `WindowFocusHelper` cho `image-editor/gui`**:
   - Trong `crates/apps/image-editor/gui/src/main.rs`:
     - Thay `focus_seq` đơn thuần bằng `PendingActivationTokenSlot` + `WindowFocusHelper` (giống Viewer & Manager) để `focus_hook` lưu `token` nhận từ `EditorCommand::ActivateWindow { activation_token }` và gọi `self.focus_helper.restore_and_focus(...)` + `self.focus_helper.sync_attention_state(ctx)`.

3. **Xin & truyền `XDG_ACTIVATION_TOKEN` khi gọi Companion Apps ở cả 3 app**:
   - **Image Viewer** (`crates/apps/image-viewer/gui/src/main.rs`):
     - `launch_viewer_companion_editor` & `launch_viewer_companion_manager`: nhận thêm `activation_token: Option<&str>`, gọi `launch_companion_app_with_activation`.
     - Tại các điểm xử lý intent (`BackToManagerRequested`, mở Editor) trong `update`: nếu cửa sổ đang focus, gọi `self.focus_helper.request_activation_token(frame.winit_window(), ...)` và truyền vào.
   - **Image Manager** (`crates/apps/image-manager/gui/src/main.rs`):
     - `launch_manager_companion_viewer`, `launch_manager_companion_editor`, `launch_manager_companion_manager`: nhận thêm `activation_token: Option<&str>` và truyền từ `self.focus_helper.request_activation_token(frame.winit_window(), ...)`.
   - **Image Editor** (`crates/apps/image-editor/gui/src/main.rs`):
     - `launch_editor_companion_viewer`, `launch_editor_companion_manager`: tương tự Viewer/Manager.

---

### Bước 3: Đồng bộ Git Cross-Repo & Kiểm chứng Cuối

1. Commit & push `photon-framework` lên `origin/main`.
2. Tắt `[patch]` trong `/home/huynhat/Projects/photon/.cargo/config.toml`, chạy `cargo update -p comp-egui-kit` để khóa `Cargo.lock` theo commit mới nhất của `photon-framework`.
3. Chạy đầy đủ cổng kiểm chứng ở `photon`:
   - `just check`
   - `just build viewer --with-headless && just build manager --with-headless && just build editor --with-headless`
   - Chạy script verify liên quan (`verify_e2e_and_bench.py`, `verify_phase6_ux_reader_modes.py`, `verify_phase7_manager.py`, `verify_phase9_editor.py`).
4. **Kiểm chứng thủ công trên KDE Plasma Wayland**:
   - Mở sẵn `photon-image-viewer` và `photon-image-editor` (để bị che bởi `photon-image-manager`).
   - Từ `photon-image-manager` đang focus, mở ảnh sang Viewer (và sang Editor) -> xác nhận cửa sổ đích **nổi lên và nhận focus trực tiếp** trên Wayland.
   - Từ Viewer đang focus, bấm **Back to Manager** -> xác nhận `photon-image-manager` nổi lên và nhận focus.
   - Xác nhận thêm trường hợp chạy nền / không focus (ví dụ gọi CLI `viewerctl wake-up` không có `XDG_ACTIVATION_TOKEN`) không bị crash và vẫn fallback về `RequestUserAttention(Critical)`.
