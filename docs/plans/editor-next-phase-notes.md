# Ghi chú Phase kế tiếp — Editor tool/sellection backlog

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
- Các thao tác trên vẫn dùng chung `EditorObjectRef`/selected object và 1 undo step.

## Transform & paint tools
- Bổ sung transform tools: **transform không lưới** và **transform có lưới** trong `grp-transform`.
- Bổ sung **Fill** tool và hoàn thiện **Gradient** tool (hiện Gradient vẫn disabled).

## Ghi chú hiện tại
- Phase hiện tại chỉ nối Move + các mode Free Transform có sẵn vào flyout của `grp-transform`.
- Không tạo fake UI cho các tool chưa có backend.
