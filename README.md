<div align="center">

# Photon Image Suite

**Bộ ứng dụng xem, quản lý và chỉnh sửa ảnh native tốc độ cao trên Linux — viết bằng Rust.**

[![Release](https://img.shields.io/github/v/release/tienv2i/photon?include_prereleases&label=Release&color=2563eb)](https://github.com/tienv2i/photon/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/tienv2i/photon/ci.yml?branch=main&label=CI)](https://github.com/tienv2i/photon/actions/workflows/ci.yml)
[![Release Build](https://img.shields.io/github/actions/workflow/status/tienv2i/photon/release.yml?label=Linux%20Packages)](https://github.com/tienv2i/photon/actions/workflows/release.yml)
[![License](https://img.shields.io/badge/License-Apache--2.0-emerald.svg)](LICENSE)

[**Tải về & Cài đặt**](#cài-đặt) · [**3 Ứng dụng**](#ba-ứng-dụng-độc-lập) · [**Phím tắt**](#phím-tắt-nhanh) · [**Plugin**](#hệ-sinh-thái-plugin) · [**Dành cho Lập trình viên**](README.dev.md)

</div>

---

## Giới thiệu

**Photon Image Suite** là bộ 3 ứng dụng xử lý ảnh độc lập, khởi động tức thì và tối ưu RAM/GPU cho Linux (Wayland & X11):

| Ứng dụng | Vai trò | Lệnh khởi chạy |
|---|---|---|
| **Photon Viewer** | Trình xem ảnh, đọc truyện/PDF, chỉnh sửa nhanh & OCR/dịch ảnh | `photon-image-viewer` |
| **Photon Manager** | Trình duyệt & quản lý thư viện ảnh dung lượng lớn, xử lý hàng loạt | `photon-image-manager` |
| **Photon Editor** | Trình chỉnh sửa ảnh đa lớp không phá hủy (Raster, Vector, Text, Filter) | `photon-image-editor` |

> Bạn là lập trình viên muốn build từ mã nguồn, viết plugin, hoặc dùng CLI/MCP automation? Xem tài liệu riêng tại **[README.dev.md](README.dev.md)**.

---

## Ba ứng dụng độc lập

### 1. Photon Viewer — Xem ảnh siêu nhanh
- **Mở ảnh không chờ đợi (Zero-wait open)**: giải mã ảnh chính ngay lập tức trong khi quét thư mục chạy nền.
- **Hiển thị mượt ảnh siêu lớn**: tự động chuyển giữa Single Texture, Tiled LOD `512×512` và Streamed Overview — giữ mức RAM ổn định ngay cả với ảnh >100 MP.
- **Đa định dạng**: PNG, JPEG, WebP, GIF/APNG (động), AVIF, HEIC/HEIF, JPEG XL, SVG, TIFF, BMP, TGA, EXR, ICO, PSD, OpenRaster (`.ora`), RAW, cùng tài liệu nén **CBZ/CBR/ZIP** và **PDF**.
- **Chế độ đọc (Reader Modes)**: Single, Dual Page (Manga RTL / LTR), Vertical Strip, và Filmstrip ảo hoá.
- **Quick Edit & Export**: xoay/lật, cắt theo tỉ lệ/khổ giấy/LoRA, thay đổi kích thước (có sẵn bộ khổ giấy **A4, A3, A5, US Letter, Photo 4×6/5×7** và độ phân giải chuẩn), xuất PNG/JPEG/WebP/AVIF/PDF.
- **Tích hợp Plugin**: hỗ trợ OCR & dịch chữ ngay trên ảnh (`ocr-translate`), xoá watermark (`dewatermark`), tách nền AI (`rembg`).

### 2. Photon Manager — Quản lý thư viện ảnh lớn
- **Ảo hoá mượt `O(visible)`**: duyệt hàng chục nghìn ảnh theo dạng Grid, List hoặc Details không giật lag.
- **Bộ nhớ đệm thumbnail QOI (`.phth`)**: tải lại thư viện tức thì, tiết kiệm ổ cứng và CPU.
- **Tìm kiếm & lọc nhanh**: lọc theo định dạng, kích thước, tỷ lệ, từ khoá; sắp xếp tức thì.
- **Batch Processing**: đổi tên, chuyển đổi định dạng và resize hàng loạt (hỗ trợ khổ giấy A4/Letter, độ phân giải chuẩn & LoRA).
- **Chuyển tiếp tức thì (< 5 ms)**: mở ảnh trực tiếp sang Photon Viewer hoặc Photon Editor qua IPC.

### 3. Photon Editor — Chỉnh sửa ảnh đa lớp không phá hủy
- **Canvas phân mảnh thưa `256×256` CoW**: hỗ trợ canvas tới `16K×16K`, nhân bản layer gần như `0 B` RAM, lịch sử Undo/Redo giới hạn bộ nhớ thông minh.
- **Hệ thống Layer đầy đủ**: Raster, Vector, Text, Adjustment Layer, **Layer Group (`Ctrl+G`)**, Layer Mask, Clipping Mask, 16+ chế độ hoà trộn (W3C), **Fill Opacity**, **Color Tag**, và **Blend-If** theo kênh độ sáng.
- **Màu sắc & Bộ lọc với Live Preview**:
  - **`Filter → Levels…` (`Ctrl+L`)**: biểu đồ Histogram tương tác kèm 3 chốt kéo Input (Black/Gamma/White), thanh kéo Output, nút `Auto` & `Reset`, chọn từng kênh RGB/R/G/B.
  - **`Curves` (`Ctrl+M`)**, `Brightness/Contrast`, `Exposure`, `Hue/Saturation` (`Ctrl+U`), `Color Balance` (`Ctrl+B`), `Vibrance`, `Black & White`, `Invert`, `Desaturate`, `Threshold`, `Posterize`.
  - **Bộ lọc không gian**: Gaussian Blur, Box Blur, Motion Blur, Unsharp Mask, Sharpen, High Pass, Add Noise, Median, Mosaic, Vignette — gom chung trong **`All Filters…`** có xem trước trực tiếp (không làm mờ canvas) và tôn trọng vùng chọn/mask.
- **Công cụ vẽ & Vector chuyên nghiệp**:
  - **Select (`V`)** chọn đối tượng từ trên xuống xuyên layer với khung bounding box gọn gàng; **Path Select (`Shift+P`)** chỉnh sửa trực tiếp anchor & tay nắm Bézier (cắt, nối, xoá đoạn, bẻ góc/bo cong, scale/rotate nhóm node).
  - **Pen / Bézier (`P`)** hỗ trợ snap điểm cuối, double-click tự khép kín, đổi nhanh độ dày viền (`[`/`]`) & màu fill/stroke ngay khi vẽ; vẽ trực tiếp lên Raster layer hoặc tạo Vector layer mới.
  - **Shape (`U`)**, **Path Booleans** (Union, Subtract, Intersect, Exclude), **Brush/Eraser/Clone/Heal**, **Fill & Gradient**, **Liquify (`Shift+X`)**.
- **Biến đổi & Căn chỉnh**:
  - **Free Transform (`Ctrl+T`)**: Scale, Rotate, Skew, Distort, Perspective và **3×3 Bicubic Mesh Warp** (7 preset uốn cong + kéo lưới 16 điểm).
  - **Snap & Smart Distance Guides**: hít mép/tâm canvas, guideline, layer và hiện khoảng cách `px` trực quan.
- **Tạo tài liệu mới (`Ctrl+N`)**: hỗ trợ kích thước từ **Clipboard**, **Khổ giấy in 300 DPI** (`A4`, `A3`, `A5`, `A6`, `B5`, `US Letter`, `US Legal`, `US Tabloid`, `Photo 4×6"`, `Photo 5×7"`), độ phân giải chuẩn (`1080p`, `2K`, `4K`, `Story 9:16`) và AI/LoRA buckets.
- **Định dạng dự án**: đọc/ghi **OpenRaster (`.ora`)**, nhập **Adobe Photoshop (`.psd`)**, xuất an toàn PNG/JPEG/WebP/AVIF/TIFF/PDF.

---

## Cài đặt

Tải gói cài đặt tương ứng với bản phân phối Linux của bạn tại trang **[GitHub Releases](https://github.com/tienv2i/photon/releases)**.

### Debian / Ubuntu / Linux Mint (`.deb`)
```bash
sudo apt install ./photon-image-suite_*_amd64.deb
```

### Fedora / RHEL / openSUSE (`.rpm`)
```bash
# Fedora / RHEL
sudo dnf install ./photon-image-suite-*.x86_64.rpm

# openSUSE
sudo zypper install ./photon-image-suite-*.x86_64.rpm
```

### Arch Linux / Manjaro / EndeavourOS (`.pkg.tar.zst`)
```bash
sudo pacman -U ./photon-image-suite-*-x86_64.pkg.tar.zst
```

### AppImage (Mọi bản phân phối Linux)
```bash
chmod +x photon-image-suite-*-x86_64.AppImage

# Mở Photon Viewer (mặc định)
./photon-image-suite-*-x86_64.AppImage

# Mở Photon Manager hoặc Photon Editor
./photon-image-suite-*-x86_64.AppImage manager
./photon-image-suite-*-x86_64.AppImage editor
```

### Flatpak (`.flatpak`)
```bash
flatpak install --user ./photon-image-suite-*-x86_64.flatpak

# Chạy ứng dụng
flatpak run io.github.tienv2i.Photon
flatpak run --command=photon-image-manager io.github.tienv2i.Photon
flatpak run --command=photon-image-editor io.github.tienv2i.Photon
```

---

## Phím tắt nhanh

### Photon Viewer
| Phím tắt | Tác dụng |
|---|---|
| `←` / `→` hoặc `Space` / `Backspace` | Ảnh trước / Ảnh tiếp theo |
| `+` / `-` / `0` / `1` | Phóng to / Thu nhỏ / Fit màn hình / 100% |
| `F` / `F11` | Toàn màn hình |
| `R` / `Shift+R` | Xoay phải / Xoay trái 90° |
| `E` | Bật/tắt bảng Quick Edit |
| `Ctrl+Shift+S` | Xuất ảnh (Export) |

### Photon Editor
| Phím tắt | Tác dụng |
|---|---|
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` | Tạo mới / Mở tệp / Lưu |
| `V` / `Shift+P` / `P` / `U` | Select / Path Select / Pen / Shape |
| `B` / `E` / `G` / `T` / `C` | Brush / Eraser / Fill & Gradient / Text / Crop |
| `[` / `]` | Giảm / Tăng kích thước nét vẽ hoặc viền |
| `Ctrl+T` | Free Transform & 3×3 Mesh Warp |
| `Ctrl+L` / `Ctrl+M` / `Ctrl+U` / `Ctrl+B` | Levels / Curves / Hue-Saturation / Color Balance |
| `Ctrl+F` / `Shift+X` | Lặp lại Filter gần nhất / Liquify |
| `Ctrl+G` | Nhóm các layer đang chọn (Layer Group) |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo |

---

## Hệ sinh thái Plugin

Photon hỗ trợ mở rộng bằng plugin ngoài tiến trình (JSON-RPC) trong menu **`Tools`** và thanh bên phải:
- **`photon.ocr-translate`**: nhận diện chữ (OCR) và dịch trực tiếp trên vùng ảnh.
- **`photon.dewatermark`**: xoá watermark bằng AI.
- **`photon.rembg`**: tách nền tự động.

Quản lý và bật/tắt plugin tại `Settings → Plugins` trong từng ứng dụng.

---

## Cấu hình & Dữ liệu người dùng

Mỗi ứng dụng lưu cấu hình riêng biệt theo chuẩn XDG:
- Viewer: `~/.config/photon-image-viewer/config.json`
- Manager: `~/.config/photon-image-manager/config.json`
- Editor: `~/.config/photon-image-editor/config.json`

---

## Giấy phép

Phát hành theo giấy phép **Apache-2.0**. Xem [LICENSE](LICENSE).
Đóng góp mã nguồn, báo lỗi hoặc đề xuất tính năng tại [GitHub Issues](https://github.com/tienv2i/photon/issues) và xem hướng dẫn kỹ thuật tại **[README.dev.md](README.dev.md)**.
