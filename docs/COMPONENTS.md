# L2 Shared Components — API Reference (`crates/components/comp-*`)

> Phiên bản `0.1.8-dev` · đối chiếu trực tiếp mã nguồn ngày 2026-12-04.
>
> **Nguyên tắc**: mọi widget nhận `&egui::Context` / `&mut egui::Ui` và trả về `egui::Response`
> / `InnerResponse<R>` gốc — **không bọc lại `egui`**. L2 không phụ thuộc `fw-*` hay `crates/apps/*`.
> Tính năng chỉ một app dùng (Filmstrip của Viewer, Toolbar của Viewer…) nằm ở app-local.

Nội dung:

1. [`comp-egui-kit`](#1-comp-egui-kit--ui-kit-dùng-chung) — theme, DPI, font, icon, widget, sidebar, dialog
2. [`comp-egui-viewport`](#2-comp-egui-viewport--viewport-lod--reader) — fit transform, tile pool, reader layout
3. [`comp-image`](#3-comp-image--decode-container-edit-color--cache)
4. [`comp-dir-scan`](#4-comp-dir-scan--quét-thư-mục-browser-fs_ops)
5. [`comp-open`](#5-comp-open--bảng-định-dạng-và-virtualentry)

---

## 1. `comp-egui-kit` — UI Kit dùng chung

Phụ thuộc `egui` nhưng **không** kéo `eframe`/`winit`, nên dùng được từ headless (render off-screen
hoặc test layout). `check_deps.py` xếp crate này vào nhóm cấm với `*-core`/`*-host`/`*-cli`.

### 1.1 `theme`

| Item | Vai trò |
|---|---|
| `ThemeMode` | `Dark` · `Light` · `System` |
| `ThemeController::sync(ctx, mode, font_scale, family)` | áp palette + text style mỗi frame, **không tích luỹ** `Style.text_styles`, đặt `style.interaction.selectable_labels = false` để nhãn tĩnh không cướp click/kéo hoặc đổi con trỏ I-beam |
| `PaletteTokens` | `bg_app` · `bg_surface` · `bg_elevated` · `bg_canvas` · `border` · `border_strong` · `text_*` · `accent` |
| `DesignTokens` | `SPACE_XS/SM/MD` · `RADIUS_*` · `CONTROL_HEIGHT` · `STATUSBAR_HEIGHT` |
| `AntiAliasingMode` / `apply_anti_aliasing` | `Off` · `Smooth` · `HighQuality` → cấu hình tessellation |
| `active_palette` | đọc palette đang áp dụng |

### 1.2 `dpi`

| Item | Vai trò |
|---|---|
| `DesktopEnvironment` | `Gnome` · `Kde` · `Windows` · `Unknown` |
| `WindowBackend` | `Wayland` · `X11` · `Win32` · `Unknown` |
| `DpiController::sync(ctx, ui_scale_pct, font_scale_pct)` → `ScaleState` | tính `effective_zoom_factor`, `os_text_scale`, `native_pixels_per_point` |
| `resolve_scale_state` | hàm thuần để unit-test 4 bất biến DPI |

Bất biến: `effective_zoom_factor == user_ui_scale`; trên X11/Windows `os_text_scale == 1.0`;
**không** nhân `native_pixels_per_point`/`GDK_SCALE` vào `ctx.set_zoom_factor`.

### 1.3 `fonts`

| Item | Vai trò |
|---|---|
| `FontSourcePolicy` | `BuiltinNotoOnly` (mặc định) · `SystemUi` · `CustomFontFiles` |
| `FontManager::sync_policy(ctx, desktop, &policy)` → `ActiveFont` | cài font vào `egui`, trả family đang dùng |
| `FontChoice` | lựa chọn UI: `BuiltinNoto` · `SystemUi` · `CustomFont` |
| `install_builtin_noto` | nhúng `NotoSans-Regular.ttf` — **0 lượt mở font hệ thống** |

### 1.4 `icons`

`Icon` enum + `paint_icon(ui, rect, icon, color, size)`; `set_use_svg_icons(ctx, bool)` để chuyển
giữa **vector painter** thuần `egui` và **SVG (Lucide 24×24 qua `resvg`/`usvg`)**.

Nhóm icon: điều hướng (`ArrowLeft/Right/Up/Down`, `ChevronDown`), tệp (`OpenFile`, `FolderOpen`,
`Folder`, `Save`, `Rename`, `Copy`, `Paste`, `Trash`), xem (`ViewGrid`, `ViewList`, `ViewTable`,
`ZoomIn`, `ZoomOut`, `Fit`, `ActualSize`, `RotateCcw/Cw`, `FlipH/V`), panel (`FloatPanel`,
`DockPanel`, `Info`, `Inspector`, `Filmstrip`, `ColorPalette`), công cụ Editor (`SelectRect`,
`SelectEllipse`, `Lasso`, `PolyLasso`, `MagneticLasso`, `MagicWand`, `PenTool`, `DirectSelect`,
`ShapeRect`, `ShapeEllipse`, `ShapePolygon`, `ShapeStar`, `ShapeLine`, `FreeTransform`, `Gradient`, `SunContrast`, `Exposure`, `Curves`, `Histogram`, `Sparkles`, `Blur`,
`Sharpen`, `Noise`, `Mosaic`, `AlignLeft/CenterH/Right/Top/CenterV/Bottom`, `DistributeH/V`), và
hành động (`Edit`, `Print`, `Resize`, `Export`, `Search`, `Eye`, `Star`, `Pin`, `Check`, `Settings`, `Fullscreen`).

### 1.5 `widgets`

Bố cục & điều khiển:

| Widget | Dùng khi |
|---|---|
| `segmented_control` / `segmented_control_sized` | **2–3** tuỳ chọn ngang cấp, khối liền có `border_strong` + separator dọc |
| `ComboBox` (egui gốc) | **≥ 4** mục hoặc có `Custom…` |
| `setting_row` / `setting_toggle_row` + `toggle_switch` | Settings grid 2 cột, value/toggle thẳng **một mép phải chung** |
| `setting_dimensions_row` | cụm nhập kích thước (W/H/Ratio) |
| `setting_input_action_row` | input + nút action (`Browse…`) cùng hàng, `InputActionSizing::{Fluid, Compact}` |
| `preset_color_dropdown` + `paint_alpha_checkerboard` | **một** dropdown màu duy nhất, `Custom…` mở `color_picker_dialog` → hiển thị `Custom #RRGGBB` |
| `dual_list_organizer` / `dual_list_organizer_with_priority` | Quick Actions 2 cột: `Add >` / `< Remove` / `↑` `↓` / `Pin`; `OrganizerHeight::Fill` giãn theo chiều cao |
| `labeled_scrubber` (`ScrubberSpec`) | số có nút `<` `>` hai bên, kéo để thay đổi |
| `breadcrumbs_bar`, `filter_search_bar` | thanh đường dẫn & ô lọc |
| `thumbnail_card`, `list_row`, `details_table_header`, `details_table_row` | 3 chế độ xem của Manager |
| `empty_state` (`EmptyStateSpec`), `status_banner`, `section_heading`, `key_value_row`, `truncated_label` | khối thông tin & trạng thái rỗng |
| `toolbar_icon_button`, `toolbar_separator_sized`, `edge_nav_button`, `sized_button` | toolbar cao thay đổi theo `ToolbarIconSize` |

### 1.6 `size_binding` & `size_presets` *(mới trong `0.1.7-dev`)*

| Item | Vai trò |
|---|---|
| `SizeBinding` (`new(w, h)`, `reset(w, h)`, `can_toggle`, `set_blank`, `set_pixels_preserving_ratio`) | model Width / Height / Ratio của một ảnh |
| `SizeLocks::new(w, h, ratio)` / `.toggle(field)` / `.free_field()` | ràng buộc **đúng 2 khóa** trong 3 trường; `free_field()` là trường được tính lại |
| `SizeUnit` | `Px` · `Pt` · `In` · `Cm` · `Mm` (kèm `pixels_per_unit`, `to_pixels`, `from_pixels`, `decimals`) |
| `SizeBindingNode` | một trường số + unit + trạng thái khóa |
| `parse_ratio("16:9" / "1.5" / "3/2")` / `format_ratio` | đọc & in ratio |
| `RATIO_PRESETS` | 9 tỷ lệ hay dùng (`1:1`, `4:3`, `3:2`, `16:9`, `9:16`, `2:3`, `3:4`, `21:9`, `Free`) |
| `LORA_1024` / `LORA_768` | bucket kích thước chia hết cho 64, chọn tier theo **diện tích pixel** |
| `lora_presets_for(w, h)` | trả danh sách preset gần nhất cho ảnh nguồn |

Dùng ở Viewer Quick Edit (Resize) và Editor (New Document, Image Size, Canvas Size, Crop).

### 1.7 `sidebar`

| Item | Vai trò |
|---|---|
| `SidebarSide` | `Left` · `Right` |
| `SidebarDockStyle` | `Card` (Viewer/Manager) · `CardTransparent` · `Seamless` (Editor) |
| `PanelChrome` | `Card` · `Seamless` |
| `sidebar_container` / `sidebar_container_side` | khung dock, nhận `top_inset`/`bot_inset` **một lần** |
| `sidebar_panel` / `sidebar_panel_tabbed` | panel 1 tab / nhiều tab (`SidebarPanelTab`) |
| `floating_panel` / `floating_panel_tabbed` (`FloatingPanelPlacement`) | panel nổi, kéo tiêu đề, resize đa cạnh & 2 góc dưới, khôi phục qua `SidebarDockState` |
| `sidebar_splitter` / `sidebar_seamless_splitter` | splitter trong gutter (Card) hoặc hairline overlay (Seamless) |
| `sidebar_spring` / `sidebar_spring_reserving` | hấp thụ khoảng dư **trong body**, trả `egui::Response` |
| `SidebarDockState` | serde state để lưu `ui_state.json` (Viewer/Manager) |
| `Icon::ObjectSelect` | mũi tên đặc (black arrow) cho tool Object Select, cặp với `Icon::DirectSelect` (white arrow) trong flyout `grp-select` |
| `DockTabGroup` / `TabbedSidebarDockState` | state dock động cho Editor: nhiều nhóm tab, collapse/pin/float/split; `move_tab_to_group` dùng **visual insert slot** (cùng nhóm tự trừ shift khi kéo tới sau), `split_tab_to_new_group` dùng chỉ số nhóm **trước khi rút tab** |
| `SidebarPanelOutcome` | trả `tab_rects`, `tab_secondary_clicked/pos` (context menu) và `tab_drop` (`SidebarTabDrop::Insert`/`SplitBefore`/`SplitAfter`); `has_options` có thể bật/tắt theo frame (Editor chỉ hiện `+` khi còn panel đóng) |
| `TabDragPayload` | payload DnD dùng chung: kéo tab bằng `Sense::click_and_drag()`, ghost badge theo con trỏ, vạch dọc tại vị trí chèn, vạch ngang 3px ở mép tách nhóm |

Bất biến kiểm bằng test rect:

- `Card`: `upper.bottom() + SPACE_SM <= lower.top()`.
- `Seamless`: `(upper.bottom() - lower.top()).abs() <= 0.5`, `divider_count == 1`, `content_inset >= SPACE_SM`.
- Floating luôn `Card` ở cả 3 app.
- Tab DnD: thả vào thanh tab → gộp/đổi thứ tự; thả vào mép trên nhóm hoặc mép dưới nhóm cuối → tách nhóm dọc; context menu chuột phải vẫn là fallback chính xác. Nhãn tab tự rút gọn bằng `…` khi header hẹp.

### 1.8 `dialogs`

| Module | Item | Vai trò |
|---|---|---|
| `dialogs::custom` | `menubar_row` | menu bar với `trigger_rect` (bấm 1 mở, bấm 2 đóng) |
| | `modal_dialog` / `modal_dialog_with_footer` | backdrop `Order::Middle` dưới dialog `Order::Foreground`, hỗ trợ `Key::Escape`, trả `dialog_rect`, kẹp `clamp_dialog_rect` |
| | `dialog_footer` (`DialogFooterSpec`) | preset `restore_ok_cancel_apply` → `Restore Default --- OK \| Cancel \| Apply` (hỗ trợ `.with_enabled(bool)`); cũng có `ok_cancel`, `close_only`, `custom` |
| | `settings_dialog` → `SettingsDialogResponse` | `DEFAULT_SETTINGS_WIDTH = 620.0 pt` (vừa 5 tab không cắt chữ khi mở); trả `action`, `restore_default_clicked`, `ok_clicked`, `cancel_clicked`, `apply_clicked`, `dialog_rect`, `tab_rects`, `footer_button_rects` |
| | `confirm_dialog` | hộp xác nhận 1–2 nút |
| | `popover_window` / `popup_menu` / `popup_menu_with_options` / `owned_popup_menu_with_options` | popover với `trailing_check`, `stay_open_ids`, tự lật lên trên theo `trigger_rect`, `PopupMenuEntry::Segmented` / `OwnedPopupMenuEntry`; các menu Options của 3 app thống nhất `stay_open_ids: &[]` |
| | `compute_context_menu_pos` | kẹp vị trí menu ngữ cảnh trong màn hình |
| | **`clamp_dialog_rect`** | kẹp dialog trong work area — sửa lệch biên khi cửa sổ bị thu nhỏ dưới title bar |
| `settings_shared` | `CommonUiPrefs`, `appearance_settings_section`, `companion_apps_settings_section`, `collect_settings_semantic_items` | giao diện Appearance & Companion Apps dùng chung cả 3 app, kèm `FontChoice::CustomFile` |
| `window_focus` | `WindowFocusHelper`, `PendingActivationTokenSlot`, `launch_companion_app_with_activation` | kích hoạt cửa sổ đa nền tảng + Wayland `xdg_activation_v1` cho cả 3 app |
| `plugin_ui` | `render_plugins_tab_step`, `render_plugin_detail_modal_step`, `render_plugin_panel_body`, `plugin_settings_dialog`, `param_control` (phối hợp `fw_shell::{PluginSettingsHost, PluginExtensionCatalog}`) | tab `Plugins` dùng chung 3 app (cô lập theo `target_app`, cài/bật/tắt/gỡ, modal tải model AI) & renderer panel plugin khái quát (`PluginPanelViewModel`, `PluginParamField`, `options_from_models`, `enabled_when`/`visible_when`, `swap_with`, split result, region list) |
| `dialogs::color_picker` | `color_picker_dialog` → `ColorPickerOutcome` | HSV wheel + thanh Value + nhập `#RRGGBB`/R-G-B + swatch + nút **Pick** (XDG Portal `Screenshot.PickColor`) |
| `dialogs::system` | `PendingDialog::pick_screen_color` | hút màu màn hình qua `libdbus-1.so.3` (lazy `dlopen`) |
| | `ClipboardService` | text + RGBA image qua `arboard` |
| | `open_with_system_app_picker`, `copy_file_to_dir`, `move_file_to_dir`, `move_to_trash`, `delete_file_permanently` | thao tác tệp qua `rfd` + `gio`/FreeDesktop Trash |

### 1.9 `drop_target`

`poll_file_drop(ctx)` → danh sách path được kéo thả; `paint_drop_overlay` vẽ viền gợi ý.

---

## 2. `comp-egui-viewport` — Viewport, LOD & Reader

### 2.1 Root

| Item | Vai trò |
|---|---|
| `compute_viewport_transform_dpi` | ma trận fit/zoom/pan theo DPI |
| `compute_safe_fit_rect` | vùng an toàn trừ toolbar trên + statusbar dưới (0 clipping) |
| `compute_top_bottom_bar_overlap` / `compute_edge_nav_overlap` | phát hiện va chạm để auto-hide overlay |
| `compute_startup_window_fit` / `compute_startup_window_fit_for_screen` | tính cỡ cửa sổ khởi động, tôn trọng `min_width_pt`/`min_height_pt` |
| `paint_transformed_texture_rect` | vẽ `Mesh` xoay 90/180/270° + lật H/V trên GPU, không copy pixel |
| `rotation_deg_to_quarters` | chuẩn hoá góc xoay |
| `GenerationTextureCache` | cache texture theo generation, tự huỷ khi generation đổi |
| `request_viewport_screenshot` | yêu cầu chụp framebuffer |

### 2.2 `tiled`

`TiledViewportPool` + `TiledPaintCtx` (gồm `defer_tile_uploads`, `rotation_quarters`, `flip_h`, `flip_v`) và `MutableTiledPaintCtx` (Editor).
Tile `512×512` + viền guard 1 px, LRU lazy-delete O(1), upload qua `glTexSubImage2D` chỉ cho tile trong vùng nhìn,
trì hoãn upload khi đang kéo resize; `mark_canvas_rect_stale` giữ nguyên tile cũ đang hiển thị và báo `stale_visible_tiles` để cập nhật in-place không nháy chớp.

### 2.3 `thumb_pool`

`ThumbnailTexturePool` — LRU bounded theo byte, tối đa `MAX_THUMB_UPLOADS_PER_FRAME = 4` upload/frame.
Dùng chung cho Filmstrip, Manager Grid và Editor Asset Strip.

### 2.4 `reader`

| Item | Vai trò |
|---|---|
| `ManhwaFitKind` | `Auto` · `Width` · `Original` |
| `compute_dual_spreads` / `dual_spread_slots` | ghép 2 trang, tách trang bìa, giữ ảnh ngang đơn trang |
| `step_dual_spread_index` | tiến/lùi theo spread |
| `compute_dual_page_rects` | rect từng trang trong spread (RTL/LTR) |
| `compute_manhwa_strip_layout` / `manhwa_index_at_y` | cột dọc liên tục theo aspect ratio, map Y → chỉ số trang |

### 2.5 `window_control`

State machine đa-frame cho resize/wake-up an toàn trên Wayland:

| Item | Vai trò |
|---|---|
| `WindowCommandController` | chạy state machine qua nhiều frame, trả `WindowCommandOutcome` |
| `WindowCommandSpec` / `WindowResizeSpec` | mô tả lệnh & kích thước |
| `WindowResizeUnit` | `PhysicalPx` · `LogicalPt` |
| `WindowControlKind` | `WakeUp` · `Restore` · `Unmaximize` · `Maximize` · `Minimize` |
| `WindowGeometrySnapshot` | ảnh chụp hình học để xác nhận hội tụ |
| `compute_scroll_zoom_factor` | zoom theo scroll **FPS-invariant** (dùng cho Viewer + Editor) |

Trình tự an toàn: gỡ `Fullscreen`/`Maximized` ở frame N → gửi `InnerSize` ở frame N+1 → chờ
`content_rect` hội tụ hoặc báo lỗi tường minh.

---

## 3. `comp-image` — decode, container, edit, color & cache

**0% GUI, 0% L1/L3.**

| Nhóm | API chính |
|---|---|
| Decode | `decode_rgba8`, `decode_rgba8_with_options`, `decode_image_with_budget`, `probe_image`, `probe_oriented_dimensions`, `DecodeLimits` (`max_file_bytes`, `max_dimension`, `max_pixels`), `DecodeBudget` (3 tier) |
| Transform | `transform_rgba8`, `apply_edits` (`EditTransform`), `crop_rgba8_normalized`, `resize_rgba8_buffer`, `resize_rgba8` với `EditResample::{Nearest, Bilinear, Bicubic, Gaussian, Lanczos}` |
| Container | `enumerate_container_entries`, `read_zip_entry_bytes`, `probe_pdf_page_dimensions`, `render_pdf_page_rgba8` (Poppler `pdfinfo`/`pdftoppm`, không file tạm) |
| OpenRaster | `ora::read_ora` / `write_ora` — round-trip layer/mask/clipping, `1×1` cho layer trống, `mergedimage.png` stream, `Thumbnails/thumbnail.png ≤ 256×256` |
| PSD | `decode_psd_stack` / `decode_psd_stack_bytes` → `PsdStackData` / `PsdLayerData` (bọc `catch_unwind`) |
| Color | `ColorAdjustParams` + `ColorAdjustLut::from_params(...).apply_rgba8_in_place(...)` |
| Encode | `encode_png_rgba8`, `encode_png_rgba8_by_strips`, `encode_jpeg_rgb8`, `encode_image_rgba8`, `encode_image_rgba8_with_options`, `encode_rgba8_pdf` (`PdfPage`/`PdfPageLayout`) |
| Streaming | `OverviewAccumulator` (Tier-3 `StreamedOverview` `O(width)`) cho PNG 8/16-bit, TIFF, JPEG, QOI, BMP, TGA, PNM, Farbfeld, SVG/SVGZ |
| Codec lười | `dlopen("libheif.so.1")` cho HEIC/HEIF/HIF, `dlopen("libturbojpeg.so.0")` cho scaled JPEG |
| Cache | `thumb_cache::ThumbnailDiskCache` — QOI `.phth`, ghi nguyên tử, kiểm size/mtime, cắt trần dung lượng |
| Lỗi có cấu trúc | `RamBudgetExceeded`, `dimensions_exceeded`, `unsupported_format` |

---

## 4. `comp-dir-scan` — quét thư mục, browser, fs_ops

**0% GUI, 0% decoder.**

| Nhóm | API chính |
|---|---|
| Scan | quét `name-first` theo lô, **0 eager `stat()`**, `AtomicBool` huỷ hợp tác, giữ nguyên `PathBuf` (kể cả non-UTF8) |
| Volume | phân loại `StorageMedium::{TmpfsOrRam, LocalSsd, RotationalHdd, SlowMountOrFuse, NetworkOrRemote, Unknown}` qua `probe_storage_profile(path)` → `VolumeProfile`; `prefers_fast_io()` chỉ true cho tmpfs/SSD |
| `browser` | `BrowserScanEntry`, `BrowserSortField` (`Name/Modified/Size/Kind`), `SortOrder`, `ThumbSize`, `sort_browser_entries`, `compile_filter_regex`, `entry_name_matches_filter`, `scan_browser_dir`, `list_subdirectories`, `visible_linear_range` / `grid_visible_range` / `list_visible_range`, `format_bytes`, `format_modified_ms`, `entry_kind_label` |
| `fs_ops` | `copy`, `move`, `rename`, `mkdir`, `duplicate`, `trash` (`gio`/FreeDesktop Trash 1.0), `delete_permanently` |
| `format` | format kích thước/ngày theo locale |

---

## 5. `comp-open` — bảng định dạng và VirtualEntry

**0% GUI, 0% decoder** (để `*-cli` dùng trực tiếp mà vẫn nhẹ).

| Item | Vai trò |
|---|---|
| `SUPPORTED_IMAGE_SPECS` | nguồn sự thật duy nhất: `id`, `label`, `family` (`FormatFamily`), `extensions`, `mime_types` |
| `SUPPORTED_CONTAINER_SPECS` / `ContainerFormatKind` | `Cbz` · `Zip` · `Pdf` |
| `all_supported_extensions()` / `viewer_desktop_mime_string()` | sinh chuỗi cho dialog & `.desktop` `MimeType=` |
| `VirtualEntryRef` | `photon-zip://<archive>!/<entry>` · `photon-pdf://<file>#page=<n>` |
| `sniff_format_from_magic` / `sniff_container_from_magic` | magic-byte sniffer, gồm ISO-BMFF `ftyp` (HEIC/AVIF/JP2…) |
| `resolve_open_inputs` / `resolve_open_paths` / `decode_uri_or_path` → `ResolvedOpenPlan` | biến đối số CLI / drag-drop / `file://` URI thành danh sách mục mở được |
| `natural_cmp_ignore_ascii_case` | sắp xếp tự nhiên (`img2 < img10`) |

Số liệu hiện tại: **21 nhóm định dạng**, **61 phần mở rộng**, **48 MIME**.
Kiểm tra trực tiếp: `photon-image-viewerctl-dev formats`.
