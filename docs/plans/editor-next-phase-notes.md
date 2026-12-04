# Ghi chú Phase kế tiếp — Editor tool/selection backlog

> Các hạng mục dưới đây được chốt từ phản hồi người dùng trong phiên implement
> object-first selection. Không implement trong phase hiện tại; giữ lại ở đây để không quên.

## Selection & vector layer
- Khi active target là **Vector Layer** hoặc child object: ẩn marching ants / selection mask trên canvas.
- Marquee trên Vector Layer là **object marquee** (chọn item), không tạo pixel selection.
- Vector Layer không được chọn bằng cơ chế selection kiểu marquee/pixel selection.
- Adjustment layer là **panel-only object**: không hit-test canvas, không marquee, không Select All, không align/distribute.

## Path tool group (mở rộng)
- Tạo góc nhọn (corner anchor).
- Tạo góc tù/smooth anchor.
- Thêm anchor mới tại vị trí click trên segment.
- Xóa anchor.
- Convert parametric shape thành path.
- Dùng định danh node có layer và item, hỗ trợ một hoặc nhiều node, mỗi thao tác một bước Undo.
- Bổ sung scale và rotate cho nhóm node đang chọn.

## Transform & paint tools
- Bổ sung transform tools: **transform không lưới** và **transform có lưới** trong `grp-transform`.
- Bổ sung **Fill** tool và hoàn thiện **Gradient** tool (hiện Gradient vẫn disabled).

## Ghi chú hiện tại
- `Select (V)` đảm nhiệm kéo object. `grp-transform` mở Free Transform khi click.
- `Path Select (Shift+P)` đã kéo và nudge một hoặc nhiều node xuyên Vector Layer. Chỉnh node trên shape tự chuyển sang path có Undo.
- Không tạo fake UI cho các tool chưa có backend.
