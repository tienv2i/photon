# L2 Shared Components Agent — `crates/components/` (`comp-*`)

> Áp dụng kế thừa toàn bộ luật chung tại [`../../AGENTS.md`](../../AGENTS.md). Tài liệu này quy định yêu cầu riêng cho các thư viện tái sử dụng tầng **L2**.

## Sứ mệnh & Yêu cầu Từng Module

1. **Nguyên tắc chung L2**:
   - **Ưu tiên tái sử dụng & mở rộng các crate L2 hiện có, không tự ý tạo crate mới**: Trước khi viết control/logic mới, luôn kiểm tra xem `comp-egui-kit`, `comp-egui-viewport`, `comp-image`, `comp-dir-scan` hoặc `comp-open` đã đáp ứng hay có thể mở rộng thêm module/hàm dùng chung hay chưa. Hạn chế tối đa phình to danh sách workspace crates.
   - Mọi crate trong `crates/components/` là thư viện chọn lọc **dùng chung cho nhiều ứng dụng** (`Viewer`, `Manager`, `Editor`). Tuyệt đối không chứa `ViewerCommand`, `ViewerState` hay phụ thuộc `fw-*` / `crates/apps/*`.
   - Mọi tính năng chỉ dùng riêng cho 1 app (như Filmstrip của Viewer hay Toolbar riêng) phải để App-local tại `crates/apps/<app>/`.

2. **UI Kit & Viewport (`comp-egui-kit`, `comp-egui-viewport`)**:
   - **Không bọc lại `egui`**: Widget nhận `&egui::Context` / `&mut egui::Ui` (hoặc closure nội dung) và trả về `egui::Response` / `InnerResponse<R>` gốc.
   - **Tuân thủ UI Design Rules (`[op1 | op2 | op3]`, Dropdown Màu & Preset Tỷ lệ, Settings Canh Phải, Input+Action & Dual-List)**: Dùng `segmented_control` liền khối có viền + separator dọc cho `2–3` tuỳ chọn ngang cấp; ưu tiên `ComboBox` cho tập `>= 4` mục hoặc có `Custom...` (bao gồm **Preset tỷ lệ ảnh / kích thước** như `RATIO_PRESETS`, `lora_presets_for`: luôn dùng Dropdown `ComboBox` xổ xuống kèm kích thước, **không** trải thành lưới nút `horizontal_wrapped`); **ô chọn màu** dùng 1 Dropdown duy nhất (mở `color_picker_dialog` khi chọn `Custom…` rồi hiển thị **`Custom #RRGGBB`** inline, **không vẽ ô màu rời bên ngoài**); mọi Settings/Dialog item 1 dòng canh ô value/toggle switch thẳng một mép phải chung (`setting_row`, `setting_toggle_row` + `toggle_switch`, `setting_dimensions_row`); **cụm Input + Action Button** (`Browse…`, `Choose File…`, v.v.) bắt buộc dùng `setting_input_action_row` để nút luôn nằm **cùng hàng, sát mép phải** trong `ctrl_w` (không tách nút xuống dòng dưới và không hardcode bề rộng nút) với 2 chế độ: `InputActionSizing::Fluid` (ô nhập co giãn theo dialog cho text dài/path) và `InputActionSizing::Compact(w)` (ô nhập giữ gọn, khoảng trống ở giữa co giãn theo dialog cho text ngắn); Quick Actions dùng `dual_list_organizer` 2 dãy + nút đẩy qua/lại/lên/xuống; modal backdrop luôn nằm `Order::Middle` dưới Dialog (`Order::Foreground`), resize dialog chỉ qua góc dưới bên phải.
   - **Theme & Token đồng nhất**: Mọi nút, toolbar, panel, popover/modal lấy màu từ `PaletteTokens` và kích thước từ `DesignTokens` (không hardcode màu lệch tone hay làm biến dạng độ tương phản Dark/Light).
   - **Anti-Double-Scaling**: Bảo toàn 4 bất biến DPI cho GNOME Wayland/X11, KDE Plasma và Windows. Không cộng dồn `Style.text_styles` giữa các frame.
   - **Zero Font-Cache Startup**: Giữ mặc định `FontSourcePolicy::BuiltinNotoOnly` (nhúng duy nhất `NotoSans-Regular.ttf`, `0 ms` quét font hệ thống); giữ `CustomFontFiles` và optional feature `system-fonts` sẵn sàng.
   - **Luật UI 10–16 cho Dialog & Settings Shell (`AGENTS.md` §4)**: `modal_dialog*` và `settings_dialog` phải tách `id_salt` ổn định khỏi `title`, hỗ trợ `Key::Escape` theo thứ tự layering, trả `dialog_rect: Option<Rect>` thật từ `area_rect(win_id)`, giãn nội dung theo `available_width()` khi kéo rộng, giữ `preferred_size` riêng khỏi `clamp_dialog_rect`, đồng bộ `.with_enabled(can_confirm)` với `ui-tree`, bọc `color_picker_dialog` bằng `clamp_dialog_rect`, **tự động bung đủ chiều cao (`auto_fit_height`) để không bị scroll khi còn đủ không gian**, và hỗ trợ `transparent_backdrop: true` cho các dialog tinh chỉnh có `Live Preview` của Editor.

3. **Data & Media Components (`comp-image`, `comp-dir-scan`, `comp-open`)**:
   - **`comp-image`**: Luôn kiểm tra `DecodeLimits` (`max_file_bytes`, `max_dimension`, `max_pixels`) trước khi cấp phát đệm pixel; xử lý chuẩn EXIF Orientation (`1..=8`); cô lập codec nặng như `HEIC/HEIF/HIF` qua lazy `dlopen("libheif.so.1")` (`0.00 ms` chi phí khi không mở `.heic`).
   - **`comp-dir-scan`**: Duy trì quét `name-first` theo lô có `AtomicBool` huỷ hợp tác, **0 lời gọi `stat()` háo hức**, bảo toàn nguyên `PathBuf` (kể cả non-UTF8 Unix bytes).
   - **`comp-open`**: Một nguồn sự thật duy nhất cho danh sách định dạng/MIME/bộ lọc dialog, magic-byte sniffer (kể cả ISO-BMFF `ftyp`), giải mã `file://` URI và mở rộng thư mục — giữ `0` GUI và `0` image decoder để `viewer-cli` dùng trực tiếp mà vẫn nhẹ.

4. **Spacing & Border Invariants (`comp-egui-kit::sidebar` + `DesignTokens`)**:
   - **Hai spacing model, L2 sở hữu primitive — app chỉ chọn model**: `Card` (Viewer/Manager: panel độc lập, gutter `>= SPACE_SM`, border/radius riêng, floating có shadow) và `Seamless` (Editor: panel tile sát nhau, `0` gutter, border collapse thành **1 divider dùng chung** do splitter sở hữu, chỉ padding nội bộ). Floating **luôn** `Card`; không trộn 2 model trong cùng một dock.
   - **Token duy nhất & Phân tầng 3 lớp màu**: gap/padding lấy `DesignTokens::{SPACE_XS, SPACE_SM, SPACE_MD}`, border `1.0pt` từ `palette.border`/`border_strong`, bo góc `RADIUS_*`. Không thêm literal spacing mới, không tạo token trùng (`GAP_*`/`PAD_*`) khi `SPACE_*` đã đủ; ngoại lệ phải có comment. Quy ước màu: **`bg_app`** (hoặc `TRANSPARENT` lên `bg_app`) cho nền cửa sổ non-viewport, wrapper và gutter `Card`; **`bg_surface`/`bg_elevated`** chỉ cho khối chức năng (cards, toolbars, status bar, dialogs); **`bg_canvas`** dành riêng cho vùng media viewport/thumbnail wells.
   - **Border không phải spacing**: không dùng stroke dày hơn, màu đậm hơn hay `inner_margin` để "tách" hai component độc lập. Radius/shadow chỉ thuộc `Card`; panel `Seamless` docked **không** vẽ border/radius/shadow ngoài, chỉ giữ divider nội bộ header/body.
   - **Mở rộng API, không fork**: thêm biến thể style (`PanelChrome`, `SidebarDockStyle::{Card, CardTransparent, Seamless}`) vào `SidebarPanelSpec` / `sidebar_container_side` / `sidebar_splitter` với mặc định `Card` để Viewer không phải sửa call site; không copy paint code sang L3, không tạo crate mới.
   - **Splitter**: `Card` = pill trong gutter, không đè border card; `Seamless` = hairline `<= 1pt` + hit area `>= 6pt` (ưu tiên overlay `ui.interact` sau khi vẽ panel; fallback band fill `bg_surface`), double-click reset giữ nguyên.
   - **Spring**: `sidebar_spring` / `sidebar_spring_reserving` trả `egui::Response`, chỉ hấp thụ khoảng dư **trong body**; không tạo gap giữa panel, không thay panel margin, không đẩy border/control row ra khỏi dock. `reserve` phải tính separator + control row + bottom padding.
   - **Test rect bắt buộc**: `Card` → `upper.bottom() + SPACE_SM <= lower.top()`; `Seamless` → `(upper.bottom() - lower.top()).abs() <= 0.5`, `divider_count == 1`, `content_inset >= SPACE_SM`; floating → `chrome == Card`.

## Tiêu chuẩn Kiểm chứng trước khi Hoàn tất

- Kiểm tra `python3 scripts/check_deps.py`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test -p comp-image -p comp-dir-scan -p comp-open -p comp-egui-viewport -p comp-egui-kit`.
- Nếu sửa `comp-image` / `comp-egui-kit`: kiểm chứng thực tế trên ảnh thật (gồm `.heic`, `.webp`, `.svg`, EXIF xoay) và kiểm tra ảnh screenshot cả Dark & Light theme.
- Mục kiểm chứng cần thao tác tay (resize / gỡ maximize trên WM, đổi theme bằng tay, đổi resolution) → **dừng, nhờ người dùng**; không tự dựng workaround (Xvfb, DBus/WM script, vá config người dùng).
