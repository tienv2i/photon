# L1 Deep Framework Agent — `crates/framework/` (`fw-*`)

> Áp dụng kế thừa toàn bộ luật chung tại [`../../AGENTS.md`](../../AGENTS.md). Tài liệu này quy định yêu cầu riêng cho tầng hạ tầng sâu **L1**.

## Sứ mệnh & Yêu cầu Cốt lõi

1. **Tính Bền vững & Đóng băng API (`Minimal Diff`)**:
   - Không thêm abstraction hoặc thay đổi API công khai của `fw-*` nếu chưa chứng minh được có ít nhất 2 ứng dụng (`Viewer`, `Manager`, `Editor`) thực sự cần hoặc có lỗi đã tái hiện.
2. **Độ tin cậy & Tính Tất định (`Determinism`)**:
   - Mọi lệnh đi qua `Envelope<C>` -> `AppCore::dispatch` -> `Journal`; `apply_sync_for_replay` trên sandbox phải tái tạo kết quả **0 divergence** giữa GUI và Headless.
   - Mọi thao tác lưu cấu hình/trạng thái trong `fw-storage` (`config.json`, `ui_state.json`, `recent.json`) phải ghi nguyên tử (`temp -> fsync -> rename`) và tự phục hồi có backup khi tệp hỏng.
   - `fw-ipc` luôn giữ trần khung NDJSON `1 MiB`, quyền Unix socket `0o600` và kiểm tra UID `SO_PEERCRED`.
3. **Ranh giới Phụ thuộc Tuyệt đối**:
   - `0%` phụ thuộc vào `crates/components/*`, `crates/apps/*`, bất kỳ crate GUI/windowing/renderer/dialog/font (`egui`, `eframe`, `winit`, `glow`, `wgpu`, `rfd`, `fontique`) hay image decoder (`image`, `jxl-oxide`, `resvg`, `usvg`, `psd`), kể cả trong `[dev-dependencies]`.
   - `fw-protocol` và `fw-storage` tuyệt đối không kéo `tokio`, `fw-runtime`, `fw-ipc` hay `tracing-subscriber` để giữ `viewer-cli` khởi động cực nhanh.

## Tiêu chuẩn Kiểm chứng trước khi Hoàn tất

- Bắt buộc qua `python3 scripts/check_deps.py`, `cargo test -p fw-protocol -p fw-storage -p fw-runtime -p fw-observe -p fw-shell -p fw-automation -p fw-cli` và `cargo test -p fw-ipc --features server`.
- Đảm bảo **0** thread nền, socket hay logger tự khởi tạo lúc import/static init.
