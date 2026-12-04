# Photon Image Suite

Bộ **3 ứng dụng ảnh** viết bằng Rust (egui/eframe + OpenGL), chạy nhanh, hỗ trợ ảnh lớn và đọc truyện.

| Ứng dụng | Vai trò | Binary |
|---|---|---|
| **Photon Viewer** | Xem ảnh khởi động tức thì, đọc truyện (`.cbz` / `.zip` / `.pdf`), Quick Edit, OCR & Translate vùng chọn | `photon-image-viewer` |
| **Photon Manager** | Duyệt & quản lý thư viện ảnh (`Grid · List · Details`), thao tác tệp qua XDG Trash | `photon-image-manager` |
| **Photon Editor** | Biên tập lớp không phá huỷ (layer, mask, blend mode, undo/redo), đọc/ghi OpenRaster `.ora`, nhập `.psd` | `photon-image-editor` |

Mỗi app có **3 binary** (GUI, CLI `*ctl`, Headless), đi kèm **1 cổng MCP Code Mode thống nhất** ở tầng L1:

- **GUI** — cửa sổ đồ hoạ.
- **CLI** (`*ctl`) — điều khiển cửa sổ đang chạy qua IPC, hoặc quản lý `config.json` offline.
- **Headless** — chạy một lần, không cần màn hình (script/CI/xử lý hàng loạt).
- **MCP Gateway** (`photon-mcp` / `photon-mcp-dev`) — máy chủ MCP Code Mode thống nhất (sandbox **Rhai**) tự động phát hiện và điều khiển mọi app Photon (kể cả app mới tạo bằng `just new-app`).

Phiên bản: **`0.1.9-dev`** · Giấy phép Apache-2.0.

> Lập trình viên / AI agent: xem [README.dev.md](README.dev.md).

---

## Mục lục

1. [Cài đặt](#1-cài-đặt)
2. [Photon Viewer](#2-photon-viewer)
3. [Photon Manager](#3-photon-manager)
4. [Photon Editor](#4-photon-editor)
5. [Dùng `*ctl` cho người dùng](#5-dùng-ctl-cho-người-dùng)
6. [Kết nối AI agent (MCP)](#6-kết-nối-ai-agent-mcp)
7. [Cấu hình & dữ liệu](#7-cấu-hình--dữ-liệu)
8. [Khắc phục sự cố](#8-khắc-phục-sự-cố)
9. [Tài liệu khác](#9-tài-liệu-khác)

---

## 1. Cài đặt

### 1.1 Yêu cầu hệ thống

- **Linux** — đã kiểm chứng KDE Plasma Wayland và X11 (qua Xwayland). macOS chưa hỗ trợ;
  Windows hiện chỉ có protocol/core/CLI (xem [docs/STATE.md](docs/STATE.md)).
- **OpenGL 3.3+** (backend Glow).
- **Build**: Rust ≥ 1.95 (edition 2024), `clang` + `lld`, `pkg-config`, `libgtk-3-dev`,
  `libxkbcommon-dev`, `libwayland-dev`, `libgl1-mesa-dev`.
- **Tuỳ chọn khi chạy**:

| Thư viện / công cụ | Mở khoá tính năng |
|---|---|
| `libheif.so.1` | mở HEIC / HEIF / HIF (lazy load, 0 chi phí khi không dùng) |
| `libturbojpeg.so.0` | giải mã JPEG rất lớn nhanh hơn |
| Poppler (`pdfinfo`, `pdftoppm`) | mở `.pdf` |
| CUPS (`lpstat`, `lp`) | danh sách máy in và lệnh **Print** |
| ImageMagick (`magick`) | chỉ cần cho script kiểm chứng, không cần để chạy app |

### 1.2 Build & cài

Toàn bộ lệnh dùng wrapper `just` (hoặc gọi trực tiếp `python3 scripts/app.py …`).

```bash
# Cài bản Prod vào ~/.local (không cần sudo)
just install-user all

# Cài bản Prod vào /usr/local (cần sudo)
just install all

# Đặt Photon Viewer làm ứng dụng mở ảnh mặc định
just install viewer --set-default
```

**Bản Dev (khuyên dùng khi thử nghiệm)** chạy **song song** với bản Prod: icon riêng có nhãn
“Dev”, config riêng, log riêng, socket riêng, không ghi đè bản đã cài.

```bash
just install-dev viewer                    # -> ~/.local/bin/photon-image-viewer-dev
just install-dev all --with-headless       # cả 3 app, kèm binary CLI + headless
just install-dev all --with-headless --full-icons   # thêm PNG icon + rebuild icon cache
```

Sau khi cài, các lệnh sau nằm trong `~/.local/bin` (hãy chắc thư mục này có trong `$PATH`):

```text
photon-image-viewer-dev       photon-image-viewerctl-dev       photon-image-viewer-headless-dev
photon-image-manager-dev      photon-image-managerctl-dev      photon-image-manager-headless-dev
photon-image-editor-dev       photon-image-editorctl-dev       photon-image-editor-headless-dev
photon-mcp-dev
```

Bản `-dev` là **wrapper shell** trỏ thẳng vào `target/debug/…`, nên mỗi lần `cargo build` là chạy
được ngay, không cần cài lại. Muốn cài lại bản Release cho kênh dev: `just install-dev all --release`.

### 1.3 Gỡ cài đặt

```bash
just uninstall-dev viewer     # gỡ bản Dev
just uninstall-user all       # gỡ bản Prod ở ~/.local
just uninstall all            # gỡ bản Prod ở /usr/local
```

Config và dữ liệu người dùng **không** bị xoá — xem [§7.4](#74-sao-lưu--đặt-lại).

### 1.4 Đăng ký mở ảnh từ trình quản lý tệp

Installer đã ghi `.desktop` kèm `MimeType` cho **44 MIME ảnh** và `%U` để nhận tệp.
Danh sách này **cố ý loại** `.cbz`/`.zip`/`.pdf` để không chiếm quyền mở tệp nén/tài liệu của hệ thống
(mở container trong Photon vẫn được, chỉ là không đăng ký làm handler mặc định).
Nếu menu “Mở bằng…” chưa cập nhật:

```bash
gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor
update-desktop-database ~/.local/share/applications
```

---

## 2. Photon Viewer

### 2.1 Mở ảnh / thư mục / truyện

```bash
photon-image-viewer-dev photo.jpg
photon-image-viewer-dev ~/Pictures                 # mở cả thư mục
photon-image-viewer-dev ~/comics/vol1.cbz          # đọc truyện CBZ
photon-image-viewer-dev document.pdf               # đọc PDF
photon-image-viewer-dev --new-window a.png &       # mở cửa sổ mới
photon-image-viewer-dev --reuse-window b.png       # chuyển tệp sang cửa sổ đang chạy
photon-image-viewer-dev --instance win-2 c.png     # instance riêng, config/socket riêng
```

Kéo–thả tệp/thư mục vào cửa sổ cũng mở được.

### 2.2 Định dạng hỗ trợ (21 nhóm · 61 đuôi · 48 MIME)

| Nhóm | Định dạng |
|---|---|
| Phổ thông | PNG / APNG, JPEG, WebP, GIF, BMP |
| Container hiện đại | HEIC / HEIF / HIF, AVIF, JPEG XL (JXL), JPEG 2000 (JP2/J2K/JPM/JFX) |
| Vector & phân lớp | SVG / SVGZ, PSD (xem phẳng) |
| HDR & kỹ thuật | TIFF, QOI, TGA, ICO / CUR / ICNS, PNM (PBM/PGM/PPM/PAM), OpenEXR, Radiance HDR, Farbfeld, DDS |
| Camera RAW | DNG, CR2, CR3, NEF, ARW, RAF, ORF, RW2, PEF |
| Tài liệu | `.cbz`, `.zip`, `.pdf` (cuộn theo trang) |

Kiểm tra bảng định dạng bất cứ lúc nào (không cần mở app):

```bash
photon-image-viewerctl-dev formats
```

Định dạng mở được **trong thư mục** có thêm: `dib` (BMP), `pbm`/`pgm`/`ppm`/`pam` (PNM), `ff` (Farbfeld),
`dds`, `jpf` (JPEG 2000), `svgz`, và 21 đuôi RAW máy ảnh. Danh sách đầy đủ luôn lấy từ `formats`.
`.heic` cần `libheif.so.1`, `.pdf` cần Poppler; thiếu thư viện thì chỉ định dạng đó không mở được,
các định dạng khác vẫn bình thường (codec nạp lười).

### 2.3 Phím tắt

**Điều hướng & xem**

| Phím | Tác dụng |
|---|---|
| `←` / `→` | Ảnh / trang trước · sau |
| `+` / `-` | Phóng to (×1.25) · thu nhỏ (×0.8) |
| `1` | Kích thước thật 100 % |
| `0` hoặc `R` | Fit to Window |
| `H` / `V` | Lật ngang · lật dọc |
| `[` hoặc `Ctrl+L` / `]` hoặc `Ctrl+R` | Xoay trái · phải 90° |
| `Shift+R` | Bỏ xoay |
| `F5` / `F11` | Làm mới · Toàn màn hình |
| `Ctrl+O` / `Ctrl+Shift+O` | Mở tệp · mở thư mục |

**Chế độ đọc truyện**

| Phím | Tác dụng |
|---|---|
| `S` / `D` / `M` | `Single` · `Dual` (manga, ghép đôi trang) · `Vertical` (manhwa/webtoon) |

> Tuỳ chọn đọc truyện (RTL, trang bìa riêng, khoảng cách trang, fit manhwa) mở qua menu
> **View → Reader Options** hoặc nút Reader trên toolbar. Keymap hiện **không** gán phím tắt cho
> hộp thoại này.

**Panel & công cụ**

| Phím | Tác dụng |
|---|---|
| `F` | Dải thumbnail (Filmstrip) |
| `A` | Panel **Color & Light** |
| `Q` | Panel **Quick Edit** (crop / xoay / resize / export) |
| `T` | Panel **OCR & Translate** |
| `I` / `N` | Panel **Info** · **Inspector** |
| `E` | Mở ảnh hiện tại trong Photon Editor |
| `Ctrl+Shift+E` | Hộp thoại **Export** |
| `Ctrl+P` | Hộp thoại **Print** |
| `Ctrl+,` | **Appearance & Settings** |

**Tệp & thoát**

| Phím | Tác dụng |
|---|---|
| `Ctrl+C` / `Ctrl+Shift+C` | Sao chép ảnh · sao chép đường dẫn |
| `Delete` / `Shift+Delete` | Chuyển vào Thùng rác · xoá vĩnh viễn |
| `Esc` | Đóng popover đang mở → huỷ vùng chọn OCR → thoát toàn màn hình → thoát app |
| `Ctrl+Q` | Thoát |

Menu ngữ cảnh chuột phải trên ảnh: `Open With…`, Clipboard, `Move To`, Trash, Delete, Export, Print.

### 2.4 Đọc truyện: Manga & Manhwa

- **Dual spread** — ghép 2 trang như sách; chọn đọc phải-sang-trái (RTL) hoặc trái-sang-phải (LTR);
  trang bìa có thể hiển thị riêng; ảnh ngang được giữ ở dạng đơn trang.
- **Vertical strip** — cuộn liền mạch cho webtoon/manhwa, chế độ fit `auto` / `width` / `original`.
- Đọc trực tiếp trong `.cbz`, `.zip`, `.pdf` mà không cần giải nén hay xuất trang ra đĩa.

### 2.5 Quick Edit & Export

Panel **Quick Edit** (`Q`) áp thao tác không phá huỷ lên ảnh đang xem — **tệp gốc không bao giờ bị sửa**:

- **Transform** — xoay trái/phải/180°, lật ngang/dọc, undo/redo (áp ngay bằng hàng nút icon).
- **Crop** — nhập `X`/`Y`/kích thước, kéo handle trên canvas, hoặc chọn trong 9 preset tỷ lệ.
- **Resize** — khoá 2 trong 3 giá trị Width / Height / Ratio (binder tự đổi trục khoá), preset
  bucketing **LoRA 1024 / 768**, chọn kernel resample (nearest / bilinear / bicubic / gaussian / lanczos).

Panel chỉ hoạt động ở chế độ **Single** và **không** áp dụng cho trang bên trong container
(`.cbz`/`.zip`/`.pdf`) — nút bị vô hiệu kèm giải thích.

**Export** (`Ctrl+Shift+E`) hỗ trợ: PNG, JPEG, WebP, TIFF, BMP, TGA, QOI, GIF, ICO, PNM, HDR, EXR,
Farbfeld, PDF.

> **PDF** tuỳ chọn giấy `A4` / `Letter` / `Fit to image`, chế độ fit `contain` / `cover` / `stretch`,
> lề tính bằng point.

**Print** (`Ctrl+P`) render ra PDF rồi gửi tới hàng đợi CUPS bằng `lp`. Danh sách máy in:

```bash
photon-image-viewerctl-dev printers --refresh
```

> **Color & Light (`A`)** hỗ trợ `Apply` / `Reset`, lưu đè nguyên tử tại chỗ (kèm `.bak`), và **được nướng đồng bộ** vào tệp Export và bản in PDF/Print.

### 2.6 OCR & Translate theo vùng chọn (Plugin `plugins/ocr-translate/`)

1. Mở panel bằng `T` hoặc menu **View → OCR & Translate** (chỉ nạp ở Viewer; bật/tắt/cài đặt qua **Settings → Plugins**).
2. Chọn chế độ `[Region | Pointer]`: kéo vùng trên ảnh hoặc bấm chọn nhiều vùng trong danh sách **Translation Regions**.
3. Chọn **OCR**, **Translate** hoặc **OCR + Translate** (mặc định ngôn ngữ đích `vi`, nguồn `auto`, có nút đảo ngôn ngữ).
4. Kết quả hiện thành hộp overlay trên ảnh và 2 khung `Original` / `Translated` — **không sửa pixel**.

Plugin **không** được quét lúc khởi động (0 scan, 0 spawn), chỉ phát hiện khi bạn mở panel hoặc gọi CLI.
Thư mục plugin:

```text
$PHOTON_PLUGIN_DIRS  →  ~/.local/share/photon[-dev]/plugins
```

```bash
photon-image-viewerctl-dev plugin list            # liệt kê plugin đã phát hiện
photon-image-viewerctl-dev plugin list --refresh  # quét lại
```

### 2.7 Giao diện & tuỳ biến

**Ctrl+,** → tab **Appearance**:

| Thiết lập | Giá trị |
|---|---|
| Theme | Dark · Light · System |
| Tỷ lệ giao diện / font | 75 – 200 % |
| Nền viewport | mặc định theo theme · màu tuỳ chọn `#RRGGBB` |
| Cỡ icon thanh công cụ | 4 preset 20 · 24 · 28 · 32 pt, hoặc số nguyên bất kỳ 20 – 256 pt |
| Font | Noto Sans nhúng sẵn (mặc định) · file font tuỳ chọn |
| Khác | Icon SVG, khử răng cưa, tăng tốc phần cứng |

Tab **Quick Actions** dùng 2 danh sách kiểu Office (kéo-thả / `Add >` / `< Remove` / `↑` `↓` / `Pin`):
chọn nút nào lên toolbar, thứ tự, và nút nào **ưu tiên giữ lại** khi cửa sổ hẹp. Có 32 mục khả dụng, gồm
cả mục trang trí `Separator` và khoảng giãn co dãn `Spring`, cùng các nhóm nút `ZoomGroup`, `ActionGroup`,
`NavGroup`, `ViewModeGroup` (thay cho từng nút lẻ nếu bạn muốn gọn).

Tab **Window & Startup**: chế độ cửa sổ (`multi_window` hoặc `single_window_reuse` — kết hợp với
`--reuse-window`/`--new-window`), kiểu khởi động (`auto_fit` / `remember_last_size` / `fixed_size`),
`immediate` hoặc `decode_first`, kích thước tối thiểu và cỡ cố định.

### 2.8 Mở ảnh từ ứng dụng khác

- **Back to Photon Manager** — mở thư mục hiện tại trong Manager.
- **Companion Apps** — cấu hình mở bằng Photon Editor hay ứng dụng hệ thống, hoặc một lệnh tuỳ chỉnh.
- Mỗi app có phần Companion Applications riêng (Viewer ↔ Manager ↔ Editor).

---

## 3. Photon Manager

```bash
photon-image-manager-dev ~/Pictures
photon-image-manager-dev                       # mở thư mục khởi động đã cấu hình
photon-image-manager-dev --reveal ~/a/b.jpg    # mở thư mục cha và chọn sẵn tệp
```

- **3 chế độ xem** — `Grid` · `List` · `Details` (chuyển trên toolbar hoặc menu View).
- **Cỡ thumbnail** — `xs` · `s` · `m` · `l` · `xl` (menu View / cấu hình `manager.default_thumb_size`).
- **Explorer** — duyệt cây thư mục từ `/`.
- **Quick Access** — các thư mục hay dùng (cấu hình được trong `config.json` → `manager.favorites`).
- **Preview · Info & Inspector** — xem trước, kích thước, ngày, loại.
- **Sắp xếp** — theo tên / ngày sửa / kích thước / loại, tăng hoặc giảm.
- **Thao tác tệp** — Copy, Paste, Copy To, Move To, Rename, Duplicate, Move to Trash (`gio`/FreeDesktop
  Trash), Delete Permanently. Xoá vĩnh viễn luôn yêu cầu xác nhận.
- **Mở ảnh** — `Enter` mở trong Photon Viewer; menu ngữ cảnh có *Open in Photon Editor*.
- **Filter** (`Ctrl+F`) — lọc theo tên/thư mục (chuỗi con, không phân biệt hoa thường theo cấu hình).

Phím tắt (mở `Ctrl+,` hoặc menu **Help → Keyboard Shortcuts** để xem đúng danh sách này):

| Phím | Tác dụng |
|---|---|
| `Ctrl+O` / `Ctrl+L` | Mở thư mục · sửa thanh đường dẫn |
| `Ctrl+F` / `Ctrl+G` | Ô lọc (chuỗi con hoặc regex) · nhảy tới mục đang chọn |
| `Ctrl+H` | Bật/tắt tệp ẩn |
| `F5` / `F2` | Làm mới thư mục · đổi tên |
| `Ctrl+Shift+N` | Tạo thư mục mới |
| `Del` / `Shift+Del` | Chuyển vào Thùng rác · xoá vĩnh viễn |
| `Ctrl+C` / `Ctrl+V` | Sao chép · dán tệp |
| `Enter` | Mở thư mục / xem ảnh trong Photon Viewer |
| `Backspace` / `Alt+Up` | Lên thư mục cha |
| `F11` / `Ctrl+,` | Toàn màn hình · Settings |

> **Batch & Plugins** (xử lý hàng loạt, ví dụ resize/đổi định dạng cả thư mục) **chưa có** trong
> `0.1.7-dev`. Xem `docs/plans/technical-debt-and-remaining-work.md` mục T8.

---

## 4. Photon Editor

```bash
photon-image-editor-dev project.ora    # mở dự án OpenRaster
photon-image-editor-dev photo.psd      # nhập layer stack từ PSD
photon-image-editor-dev image.png      # mở ảnh làm tài liệu mới
photon-image-editor-dev                # tài liệu trống mặc định
```

### 4.1 Khả năng hiện có

- **Đa tài liệu dạng tab** — đổi tên tab (double-click hoặc `Rename Tab…`), đổi tên tệp trên đĩa (`Rename File…`), menu chuột phải trên tab và vùng trống tab bar (`Duplicate Image`, `Save/Save As/Export`, `Copy Path`, `Close`, `Close Others`, `Close to the Right`, `Close All`).
- **Canvas lớn** (tới 16 384 × 16 384) dùng tile thưa `256×256` CoW (layer trống tốn **0 byte**), mipmap tile pyramid LOD-native + song song hoá `rayon`, 3-tier projection cache (`Below`/`Active`/`Above`), và giữ GPU tile cũ tới khi tile mới sẵn sàng (chống nháy khi thao tác live).
- **Vùng chọn (Selection)** — `Marquee` (Chữ nhật / Elip), `Lasso` (Tự do / Đa giác / Nam châm), `Magic Wand`, chế độ tổ hợp (`New` / `Add` / `Subtract` / `Intersect`), Feather / Expand / Contract / Inverse / Quick Mask (`Q`), Save/Load Selection, `Ctrl+Click` Layer Thumbnail hoặc Mask Thumbnail để nạp vùng chọn.
- **Layer đa loại & Masked Layer chuẩn Photoshop** — 4 loại layer (**Paint**, **Vector**, **Text**, **Adjustment** — tạo từ nút `+` popover trên thanh đáy Layers hoặc `Layer > New ▸`), nhân bản, đổi tên (`F2`), chọn nhiều layer (`Ctrl`/`Shift+Click`), bấm chọn toàn dòng, kéo-thả sắp xếp, `Alt+Click` mắt để Solo Visibility, khoá, alpha-lock, move; **Layer Mask** (`Reveal All` / `Hide All` / `Reveal Selection` / `Hide Selection`, focus độc lập `Pixels` vs `Mask`, `Link/Unlink`, `Enable/Disable`, `Apply`, `Invert`, kéo-thả chuyển/copy mask 0-byte CoW, xem `Solo` / `Rubylith \`), **Clipping Mask** (`Ctrl+Alt+G` hoặc `Alt+Click` giữa 2 layer), và **menu chuột phải 3 ngữ cảnh** (`Layer` + plugin, `Mask`, `Background`).
- **Công cụ vẽ, Vector, Text & Transform** — **Crop** (`C`), **Brush** (`B`), **Eraser** (`E`), **Gradient** (`G`), **Eyedropper** (`I`), **Free Transform** (`Ctrl+T`: Scale/Rotate/Skew/Distort/Perspective), **Shape Tool** (`U`: flyout `Rectangle / Ellipse / Polygon / Star / Line` bằng giữ chuột / chuột phải / `Shift+U` — icon riêng từng loại, tự đặt tên theo hình, chế độ `Add to Layer` / `New Layer`), **Pen / Bézier Tool** (`P`), **Move** (`V`: chỉ kéo cả layer/selection/mask), **Object Select** (`A`: chọn/sửa VectorItem, multi-select bằng `Shift/Ctrl+Click` hoặc marquee, bbox nhóm 8 handle, align/distribute object; double-click → Node Select), **Node / Direct Select** (`Shift+A`: kéo anchor & Bézier handles, `Shift+Click` thêm điểm, `Alt+Click` Corner↔Smooth, `Convert to Path`, `Esc` về Object Select), **Text Tool** (`T`: font hệ thống qua `ttf-parser` + outline vector sắc nét).
- **Adjustments, Auto Tone & Spatial Filters** (trong menu **`Filter`**) — **Auto Tone / Auto Contrast / Auto Color**, **12 Adjustments** (`Brightness/Contrast`, `Exposure`, `Hue/Saturation`, `Color Balance`, `Vibrance`, `Levels`, `Curves` với histogram + spline tương tác, `Black & White`, `Invert`, `Desaturate`, `Threshold`, `Posterize`), **10 Filters** (`Gaussian Blur`, `Box Blur`, `Motion Blur`, `Unsharp Mask`, `Sharpen`, `High Pass`, `Add Noise`, `Median`, `Mosaic`, `Vignette`), hỗ trợ **Live Preview không làm mờ canvas**, giữ nguyên đường viền Selection, tương tác chính xác với Selection & Mask, và **Non-destructive Adjustment Layers** (0 byte tile RAM).
- **Căn lề & Phân bổ (Align / Distribute)** — 6 phép căn lề, 2 phép phân bổ đều, và nhập tọa độ số trực tiếp.
- **Kích thước ảnh & Canvas** — **Image Size…** (`Ctrl+Alt+I`, resample `Nearest`/`Bilinear`/`Bicubic`/`Gaussian`/`Lanczos`), **Canvas Size…** (`Ctrl+Alt+C`, neo 9 điểm + nền Transparent/White/Black/Custom), **Fit Layer to Canvas**.
- **Right Dock động & Properties** — dock phải dạng tab động (`Tool Options`, `Properties`, `History`, `Layers`): thêm tab bằng `+` (chỉ hiện khi còn panel đóng), kéo-thả gộp/đổi thứ tự/tách nhóm, context menu chuột phải, panel nổi, `Window → Reset Workspace`; `Properties` là inspector context-sensitive (Shape / Text / Adjustment / thông tin layer).
- **7 chế độ hoà trộn** — Normal, Multiply, Screen, Overlay, Darken, Lighten, Difference.
- **Undo/Redo** theo từng bước kéo (thao tác liên tục được gộp thành **một** bước).
- **Persistence** — đọc/ghi `.ora` khép kín layer + mask + clipping + saved selections; nhập layer từ `.psd`.
- **Export** — PNG/JPEG/WebP/… với cảnh báo khi làm phẳng (không silent flatten) và chặn ghi đè tệp nguồn.
- **Clipboard** — Copy Layer (`Ctrl+C`), Copy Merged (`Ctrl+Shift+C`), Cut (`Ctrl+X`), Paste (`Ctrl+V`), Paste in Place (`Ctrl+Shift+V`), Paste Into (`Ctrl+Alt+Shift+V`).
  Sau khi dán có bảng **Paste Options**: Center · Origin (0, 0) · At Cursor · Move Tool · New Doc from Paste.

### 4.2 Phím tắt

| Nhóm | Phím | Tác dụng |
|---|---|---|
| Công cụ | `V` / `H` / `Z` | Move · Hand (pan) · Zoom |
| | `M` / `L` / `W` | Marquee · Lasso (Tự do/Đa giác/Nam châm) · Magic Wand |
| | `C` / `B` / `E` / `G` / `I` | Crop · Brush · Eraser · Gradient · Eyedropper |
| | `P` / `A` / `Shift+A` / `T` / `U` | Pen (Bézier) · Object Select · Path/Node Select · Text · Shape |
| | `Ctrl+Shift+A` / `Esc` | Chọn tất cả object · Bỏ chọn object |
| | `Ctrl+T` | Free Transform (Scale / Rotate / Skew / Distort / Perspective) |
| | `[` `]` / `Shift+[/]` / `0..9` | Đổi cỡ cọ · Độ cứng · Opacity (`Shift+0..9` chỉnh Flow) |
| Xem | `+` / `-` / `0` / `1` | Zoom in · out · Fit · 100 % |
| | `F11` | Toàn màn hình |
| Tệp & Ảnh | `Ctrl+N` / `Ctrl+O` | Tài liệu mới · Mở |
| | `Ctrl+Alt+I` / `Ctrl+Alt+C` | Image Size… · Canvas Size… |
| | `Ctrl+S` / `Ctrl+Shift+S` | Lưu · Lưu thành… |
| | `Ctrl+Shift+E` / `Ctrl+W` / `Ctrl+Alt+W` | Export · Đóng tab · Đóng tất cả |
| Sửa | `Ctrl+Z` / `Ctrl+Shift+Z` (hoặc `Ctrl+Y`) | Undo · Redo |
| | `Alt+Backspace` / `Ctrl+Backspace` | Fill Foreground · Fill Background (lên Pixel hoặc Mask) |
| Layer & Mask | `Ctrl+Shift+N` / `Ctrl+Shift+Alt+N` | New Layer… (dialog) · Tạo nhanh layer trống |
| | `Ctrl+J` / `Ctrl+Shift+J` / `F2` | Duplicate / Layer via Copy · Layer via Cut · Đổi tên Layer |
| | `Ctrl+Alt+G` / `Ctrl+/` / `/` | Clipping Mask · Khoá Layer · Lock Transparent Pixels |
| | `Ctrl+I` (đang focus Mask) / `\` | Đảo ngược Layer Mask · Bật/tắt Rubylith Mask Overlay |
| | `Ctrl+C` / `Ctrl+Shift+C` / `Ctrl+X` / `Ctrl+V` | Copy layer · Copy merged · Cut · Paste |
| Vùng chọn | `Ctrl+A` / `Ctrl+D` / `Ctrl+Shift+D` / `Ctrl+Shift+I` | Select All · Deselect · Reselect · Inverse |
| | `Q` / `Ctrl+H` | Quick Mask Mode · Ẩn/hiện đường kiến bò |
| Màu | `X` / `D` | Đảo màu · Đặt lại màu mặc định |
| Khung | `Ctrl+R` / `Ctrl+;` / `Ctrl+'` | Rulers · Guides · Pixel grid |
| Khác | `Ctrl+,` / `Ctrl+Q` | Settings · Thoát |

### 4.3 Kế hoạch nâng cấp tiếp theo

Toàn bộ bộ công cụ cốt lõi của Photon Editor (`Move`, `Hand`, `Zoom`, `Marquee`, `Lasso`, `Magic Wand`, `Crop`, `Brush`, `Eraser`, `Gradient`, `Eyedropper`, `Pen`, `Path Select`, `Text`, `Shape`, `Free Transform`, `Adjustments`, `Filters`, `Align/Distribute`) đã hoạt động. Giai đoạn UX `Shape flyout` + `Object/Node Select` + `Dynamic Tabbed Sidebar` đã hoàn tất theo [`docs/plans/editor-tools-select-and-dock-plan.md`](docs/plans/editor-tools-select-and-dock-plan.md) (bao gồm audit-fix `+` có điều kiện, `Float Tab`, và `Properties` context-sensitive).

---

## 5. Dùng `*ctl` cho người dùng

Bản CLI (`*ctl`) nói chuyện với cửa sổ đang chạy qua socket IPC và in **JSON** ra stdout. Dùng khi
bạn muốn script hoá hoặc điều khiển app từ terminal.

```bash
# Viewer
photon-image-viewer-dev ~/Pictures &
photon-image-viewerctl-dev status
photon-image-viewerctl-dev next
photon-image-viewerctl-dev zoom 2.0
photon-image-viewerctl-dev view-mode dual

# Manager
photon-image-managerctl-dev view-mode details
photon-image-managerctl-dev sort modified --order desc

# Editor
photon-image-editorctl-dev new-doc --width 1920 --height 1080
photon-image-editorctl-dev export out.png --confirm-flatten
```

### 5.1 Xử lý hàng loạt không cần màn hình

`photon-image-viewer-headless` chạy một lần rồi thoát:

```bash
# Xoay + crop + resize + xuất PNG
photon-image-viewer-headless-dev in.jpg \
    --rotate 90 --crop 0.1,0.1,0.8,0.8 --resize 1920x1080 --export out.png

# Xuất PDF khổ A4 có lề
photon-image-viewer-headless-dev in.png --export page.pdf --paper a4 --pdf-fit contain --pdf-margin 18

# Cả thư mục
for f in inbox/*.png; do
  photon-image-viewer-headless-dev "$f" --resize 1024x1024 \
    --export "out/$(basename "${f%.png}").jpg"
done
```

### 5.2 Chia sẻ phiên để báo lỗi

Mỗi lệnh đều được ghi vào **journal** (JSONL), có thể xuất ra và chạy lại để tái hiện vấn đề:

```bash
photon-image-viewerctl-dev journal export --output session.jsonl
photon-image-viewerctl-dev journal replay --input session.jsonl
```

Gửi kèm `session.jsonl` + ảnh chụp (`photon-image-viewerctl-dev debug screenshot --output bug.png`)
và vài dòng log (`photon-image-viewerctl-dev logs --last 100`). Lệnh `logs` **chỉ có ở Viewer và
Manager**; Editor dùng `journal export` + `diagnostics`.

Danh sách lệnh đầy đủ: [`docs/CLI.md`](docs/CLI.md). `*ctl-dev --help` in trợ giúp của mọi lệnh.

---

## 6. Kết nối AI agent (MCP Code Mode — `photon-mcp`)

Photon cung cấp **1 cổng MCP thống nhất** (`photon-mcp` cho Prod, `photon-mcp-dev` cho Dev;
JSON-RPC 2.0 qua stdio, protocol `2024-11-05`) chạy theo kiến trúc **Code Mode (sandbox Rhai)** ở
tầng L1 để AI agent (Claude Desktop, IDE agent, OpenCode…) điều khiển **tất cả** các app Photon
(`viewer`, `manager`, `editor`, và mọi app tạo mới sau này) chỉ qua **1 cấu hình MCP duy nhất**.

```bash
photon-mcp-dev                                         # mặc định --profile dev
photon-mcp --profile prod                              # bản Prod
photon-mcp --profile sandbox --sandbox-dir /tmp/sb     # cô lập trong sandbox
```

Cấu hình MCP client (ví dụ trong `claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "photon": { "command": "photon-mcp-dev", "args": [] }
  }
}
```

| Tool | Chức năng |
|---|---|
| `photon_search` | Tự phát hiện các app Photon đang chạy (`InstanceRecord`), tìm kiếm có lọc schema command/query (`schemars`) và catalog plugin theo từ khoá / app |
| `photon_execute` | Chạy script **Rhai** nhiều bước trong sandbox cô lập (không truy cập file/mạng trực tiếp) qua binding IPC (`apps`, `status`, `capabilities`, `diagnostics`, `query`, `dispatch`, `dispatch_raw`, `dispatch_opts`, `ui_tree`, `resize_window`, `window_control`, `debug`, `sleep_ms`) |
| `photon_screenshot` | Chụp framebuffer OpenGL của app GUI đang chạy và trả trực tiếp khối ảnh PNG (`image/png`) kèm metadata |

Mọi thao tác thay đổi trạng thái đều đi qua `IpcRequest` với `ClientKind::Mcp` và được ghi vào
`commands.jsonl` (tương thích 100% với Journal & Replay). Dùng `ui_tree("viewer")` / `ui_tree("manager")`
trong script Rhai để đọc cây `SemanticNode` và bấm đúng widget theo **semantic id** thay vì đoán toạ độ.

---

## 7. Cấu hình & dữ liệu

### 7.1 Tách biệt Prod / Dev

| Loại | Bản Prod | Bản Dev (`-dev`) |
|---|---|---|
| Config | `~/.config/photon-image-viewer/config.json` | `~/.config/photon-image-viewer-dev/config.json` |
| Trạng thái UI | `~/.local/state/photon-image-viewer/instances/<id>/ui_state.json` | `…-dev/…` |
| Log | `…/instances/<id>/logs/` | `…-dev/…` |
| Journal | `…/instances/<id>/journal/commands.jsonl` | `…-dev/…` |
| Ảnh chụp debug | `…/instances/<id>/screenshots/` | `…-dev/…` |
| Mở gần đây | `~/.local/state/photon-image-viewer/recent.json` | `…-dev/…` |
| Cache thumbnail | `~/.cache/photon-image-viewer/instances/<id>/` | `…-dev/…` |
| Socket IPC | `$XDG_RUNTIME_DIR/photon-image-viewer/instances/<id>/control.sock` | `…-dev/…` |

Tương tự cho `photon-image-manager` và `photon-image-editor`. Chi tiết từng khoá cấu hình:
[`docs/CONFIG.md`](docs/CONFIG.md).

### 7.2 Sửa cấu hình an toàn

```bash
photon-image-viewerctl-dev --pretty config path    # xem đường dẫn thật
photon-image-viewerctl-dev --pretty config show    # xem config đã chuẩn hoá
photon-image-viewerctl-dev config init             # tạo config mặc định sạch
photon-image-viewerctl-dev config validate         # kiểm tra giá trị hợp lệ
```

Mọi giá trị nằm ngoài khoảng hợp lệ đều bị **clamp** khi đọc, không làm app crash. Nên dùng giao diện
Settings hoặc `config init` thay vì sửa tay.

### 7.3 Tham số chạy dùng chung

| Tham số | Ý nghĩa |
|---|---|
| `--profile <prod\|dev\|sandbox>` | chọn profile (mặc định: `dev` với build debug, `prod` với release) |
| `--sandbox-dir <PATH>` | gốc dữ liệu cách ly hoàn toàn (test/CI) |
| `--instance <ID>` | instance riêng — chữ/số/`.`/`-`/`_`, tối đa 64 ký tự |
| `--config <PATH>` | dùng `config.json` khác |
| `--io-mode <auto\|fast\|conservative\|manual>` | chế độ I/O (Viewer, Manager) |
| `--new-window` | mở cửa sổ mới (cả 3 app) |
| `--reuse-window` | **chỉ Viewer** — chuyển tệp sang cửa sổ đang chạy |

Biến môi trường: `PHOTON_VIEWER_PROFILE`, `PHOTON_MANAGER_PROFILE`, `PHOTON_EDITOR_PROFILE`,
`PHOTON_<APP>_CONFIG`, `PHOTON_PLUGIN_DIRS`.

### 7.4 Sao lưu & đặt lại

```bash
APP=photon-image-viewer
tar -czf $APP-backup.tgz ~/.config/$APP ~/.local/state/$APP ~/.cache/$APP   # sao lưu
tar -xzf $APP-backup.tgz -C ~                                               # khôi phục
photon-image-viewerctl-dev config init --force                              # reset config
rm -rf ~/.config/$APP-dev ~/.local/state/$APP-dev ~/.cache/$APP-dev         # reset toàn bộ
```

---

## 8. Khắc phục sự cố

| Hiện tượng | Cách xử lý |
|---|---|
| Không mở được HEIC / PDF | Cài `libheif` và Poppler; kiểm tra `photon-image-viewerctl-dev formats` |
| Ảnh lỗi khi giải mã | `photon-image-viewerctl-dev --pretty query viewport-diagnostics` và xem log ở `…/logs/` |
| Ảnh rất lớn báo `RamBudgetExceeded` | Tăng `decode.ram_budget_mib` trong Settings / config (đây là bảo vệ OOM, không phải lỗi) |
| Không thấy máy in | Cài CUPS, kiểm tra `photon-image-viewerctl-dev printers --refresh` |
| Icon / menu không cập nhật sau cài | `gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor` |
| Bản Dev và Prod “lẫn” nhau | Kiểm tra `PHOTON_*_PROFILE`; dùng `photon-image-viewerctl-dev --pretty config path` |
| Hai bản cùng mở một ảnh nhưng khác cấu hình | Đúng thiết kế: profile tách config/state/cache |
| Không thấy cửa sổ mới bật lên khi mở tệp từ trình quản lý tệp trên Wayland | Đã hỗ trợ `xdg_activation_v1` (`T4`); kiểm tra `WindowFocusHelper` nếu compositor chặn focus |
| Tool trong Editor bị xám | Chỉ `Gradient`, `Text`, `Shape` còn bị vô hiệu (`T7`); `Move`, `Hand`, `Zoom`, `Selection`, `Crop`, `Brush`, `Eraser`, `Eyedropper` đã mở khoá |

Thu thập thông tin khi báo lỗi:

```bash
photon-image-viewerctl-dev status
photon-image-viewerctl-dev --pretty query viewport-diagnostics
photon-image-viewerctl-dev logs --last 100 > photon-log.txt
photon-image-viewerctl-dev debug screenshot --output bug.png
photon-image-viewerctl-dev journal export --output session.jsonl
```

> Bản `dev` **không** hiển thị kích thước cửa sổ ở title bar, trừ khi tự bật (chỉ có ở build debug
> để gỡ lỗi AutoFit).

---

## 9. Tài liệu khác

| Tệp | Dành cho | Nội dung |
|---|---|---|
| [README.dev.md](README.dev.md) | lập trình viên, AI agent | kiến trúc, lệnh wrapper, automation, quy trình kiểm chứng |
| [docs/CLI.md](docs/CLI.md) | người dùng nâng cao | đặc tả đầy đủ CLI + MCP của 3 app |
| [docs/CONFIG.md](docs/CONFIG.md) | người dùng nâng cao | mọi khoá cấu hình, đường dẫn, biến môi trường |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | dev | kiến trúc 3 tầng L1/L2/L3 |
| [docs/COMPONENTS.md](docs/COMPONENTS.md) | dev | API thư viện dùng chung L2 |
| [docs/STATE.md](docs/STATE.md) | dev | tính năng nào đã làm / đã kiểm / hoãn |
| [docs/TEST-REPORT.md](docs/TEST-REPORT.md) | dev | số liệu kiểm thử & benchmark |
| [docs/plans/technical-debt-and-remaining-work.md](docs/plans/technical-debt-and-remaining-work.md) | dev | backlog nợ kỹ thuật T1–T23 |
| [docs/plans/](docs/plans/) | dev | kế hoạch thiết kế (`editor-transform-plan.md`, …) |
| [AGENTS.md](AGENTS.md) | AI agent | luật phát triển bắt buộc |

---

## Giấy phép

Phát hành theo [Apache License 2.0](LICENSE). Copyright © 2026 `tienv2i`. Xem [NOTICE](NOTICE).
