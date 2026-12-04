# Kế hoạch Chi tiết — Tool Rail Flyouts, Phân vai Select (Object vs Node) & Dynamic Tabbed Sidebar Dock

> **Phạm vi**: `comp-egui-kit` (L2) + `editor-gui` (L3) — giữ nguyên 100% ranh giới 6-crate (`0%` GUI ở `protocol`/`core`/`host`/`headless`/`cli`) và tương thích ngược với `image-viewer` / `image-manager`.
> **Mục tiêu**: Giải quyết dứt điểm 3 nút thắt UX trong Photon Image Editor:
> 1. **Tool Rail Flyouts cho Shape (`U`)** — chọn nhanh `Rectangle / Ellipse / Polygon / Star / Line` bằng ấn giữ, chuột phải hoặc `Shift+U`, kèm icon SVG riêng và tinh gọn `Shape Options`.
> 2. **Phân vai rạch ròi giữa Object/Shape Select (`V`) và Direct/Node Select (`A`)** — hết chồng lấn hit-test và thao tác chỉnh sửa hình tự nhiên hơn.
> 3. **Dynamic Tabbed Sidebar (`DockTabGroup`)** — thoát khỏi bố cục 2 slot cố định, cho phép tạo/thêm tab (`+`), kéo thả tab giữa các nhóm, tách tab thành nhóm xếp dọc riêng, và tách `Properties` thành panel độc lập với `Tool Options`.

---

## Phần 1 — Tool Rail Flyout cho Nhóm Shape (`U`) & Tinh gọn `Shape Options`

### 1.1. Kiến trúc chọn: Hướng A (GUI Sub-kind Flyout, 0 thay đổi Protocol)
Giữ nguyên `EditorTool::Shape` trong `editor-protocol` để không phình enum hay phá CLI/replay; mở rộng `grp-shape` trong [tool_rail.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/tool_rail.rs) để hỗ trợ flyout theo `ShapeKind`.

### 1.2. Icon SVG mới trong L2 (`comp-egui-kit`)
File: [crates/components/comp-egui-kit/src/icons.rs](file:///home/huynhat/Projects/photon/crates/components/comp-egui-kit/src/icons.rs)
- Bổ sung 5 biến thể `Icon` `24×24` (stroke nhất quán `1.75`, `round` cap/join) kèm fallback painter + test `usvg::Tree::from_str`:
  - `Icon::ShapeRect` — hình chữ nhật bo góc nhẹ.
  - `Icon::ShapeEllipse` — hình tròn/elip.
  - `Icon::ShapePolygon` — đa giác lục giác đều.
  - `Icon::ShapeStar` — ngôi sao 5 cánh.
  - `Icon::ShapeLine` — đoạn thẳng chéo có 2 điểm đầu.
- Giữ `Icon::Shape` cho ngữ cảnh chung nếu cần.

### 1.3. Cơ chế Flyout & Phím tắt trên Tool Rail (`tool_rail.rs`)
File: [crates/apps/image-editor/gui/src/components/tool_rail.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/tool_rail.rs)
- Truyền `shape_opts: &mut ShapeToolOptions` vào `render_tool_rail`.
- Với `grp.id == "grp-shape"`:
  - `has_flyout = true` → tự động vẽ tam giác nhỏ góc dưới-phải trên nút `Shape`.
  - Icon hiển thị trên rail phản ánh trực tiếp `shape_opts.kind` (`ShapeRect` / `ShapeEllipse` / `ShapePolygon` / `ShapeStar` / `ShapeLine`).
  - Tooltip hiển thị rõ: `"Rectangle Tool (U) — Right-click or hold for shapes"` (cập nhật động theo `kind`).
  - **Ấn giữ `0.25s`** hoặc **chuột phải**: mở `popup_menu_with_options` gồm 5 mục (`Rectangle`, `Ellipse`, `Polygon`, `Star`, `Line`), có `trailing_check: true` cho loại đang chọn. Chọn mục nào thì cập nhật `shape_opts.kind` + phát `EditorCommand::SetActiveTool { tool: EditorTool::Shape }`.
  - **`Shift + U`**: xoay vòng 5 loại hình (`Rect → Ellipse → Polygon → Star → Line → Rect`) và tự động kích hoạt `EditorTool::Shape`.

### 1.4. Tinh gọn `Shape Options`
File: [crates/apps/image-editor/gui/src/components/right_panels.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/right_panels.rs)
- Khi đang chọn tool `Shape (U)`:
  - Tiêu đề tab/header hiển thị loại hình đang vẽ (vd: `Rectangle Options`, `Star Options`… hoặc `Shape Options` + badge ngắn).
  - **Bỏ dropdown chọn loại hình** (đã chuyển ra flyout trên Tool Rail trái).
  - Chỉ giữ **4–5 dòng gọn**:
    1. `Layer`: `[Add to Layer | New Layer]` (chỉ hiện khi active layer là Vector; nếu không thì tự tạo Vector Layer mới).
    2. `Fill`: bật/tắt + chọn màu.
    3. `Stroke`: bật/tắt + chọn màu.
    4. `Width`: scrubber độ dày nét.
    5. Tham số hình học đặc thù theo `kind`:
       - `Rect`: `Corner Radius`
       - `Polygon`: `Sides`
       - `Star`: `Points` + `Inner Ratio`
       - `Ellipse` / `Line`: không hiện hàng thừa.
  - **Không nhúng** `Shape Properties` bên dưới `Shape Options` (tách sang panel `Properties` độc lập ở Phần 3).

---

## Phần 2 — Phân vai Object/Shape Select (`V`) vs Direct/Node Select (`A`)

### 2.1. Mô hình khuyến nghị: Mô hình 2 (Kiểu Figma / Affinity — Nâng cấp `V`, Chuyên biệt hóa `A`)

| Công cụ | Phạm vi chịu trách nhiệm | Thao tác trên Canvas |
| :--- | :--- | :--- |
| **`Move / Object Select (V)`** | • **Paint / Text / Adjustment Layer**: di chuyển cả Layer như hiện tại.<br>• **Vector Layer**: chọn từng `VectorItem` (Object/Shape Select). | • Click chọn shape con trong Vector Layer (cập nhật `selected_vector_item_id`).<br>• Kéo thân shape để di chuyển.<br>• Hiện **8 handle resize** (4 góc + 4 cạnh) quanh bounding box.<br>• Hiện **Smart Handles** cho shape tham số (`Rect` Corner Radius, `Star` Inner Ratio + Apex, `Polygon` Radius/Rotate, `Line` 2 đầu mút).<br>• **Ẩn** các điểm neo Bézier để không bấm nhầm.<br>• **Double-click** vào shape → chuyển ngay sang `Node Select (A)`.<br>• `Delete` / `Backspace` → xóa shape đang chọn.<br>• Kéo ở vùng trống (hoặc giữ `Alt`/dùng `Ctrl+T`) khi muốn thao tác toàn Layer. |
| **`Node / Direct Select (A)`** | • Chuyên biệt 100% cho **cấu trúc đường Path** (Anchor points & Bézier handles). | • Trên `VectorGeometry::Path`: hiện & kéo từng **Anchor point** và **Bézier handle** (`in`/`out`), `Shift+Click` trên cạnh để thêm điểm, `Alt+Click` trên điểm để đổi `Corner ↔ Smooth`, `Delete` xóa điểm/path.<br>• Trên shape tham số (`Rect`, `Ellipse`, `Polygon`, `Star`): hiện khung nét đứt + thông báo/nút nhanh **`Convert to Path`** trong panel `Properties` (hoặc double-click lần nữa xác nhận chuyển sang Path).<br>• Nhấn **`Esc`** → quay lại `Move / Object Select (V)`. |

> **Phương án dự phòng (Mô hình 1 — kiểu Photoshop truyền thống)**: Nếu muốn giữ `Move (V)` chỉ di chuyển nguyên Layer, chuyển toàn bộ hành vi Object Select ở bảng trên vào flyout 2 mode của nhóm `A` (`Path/Object Select` mũi tên đen + `Direct/Node Select` mũi tên trắng, xoay vòng bằng `Shift+A`). Cấu trúc code tách 2 chế độ (`ObjectMode` vs `NodeMode`) trong [vector_transform_overlay.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/vector_transform_overlay.rs) là **giống hệt nhau**, chỉ khác chỗ gắn điều kiện kích hoạt (`V` vs sub-mode của `A`).

### 2.2. Thay đổi kỹ thuật chính
File: [crates/apps/image-editor/gui/src/components/vector_transform_overlay.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/vector_transform_overlay.rs)
- Tách hàm xử lý hiện tại thành 2 nhánh rạch ròi:
  1. `handle_vector_object_select(...)` + `paint_vector_object_overlay(...)`: hit-test 8 resize handles → smart handles → item body; double-click chuyển sang `EditorTool::PathSelect`.
  2. `handle_vector_node_select(...)` + `paint_vector_node_overlay(...)`: ưu tiên hit-test Bézier handles → anchor points → segment (`Shift+Click`) → item body; phím `Esc` chuyển về `EditorTool::Move`.
- Chuột & con trỏ (`CursorIcon`):
  - `ResizeNwSe` / `ResizeNeSw` / `ResizeHorizontal` / `ResizeVertical` khi hover 8 resize handles.
  - `Grab` / `Grabbing` khi kéo smart handle hoặc anchor.
  - `Move` khi hover thân shape.
  - Luôn giữ guard `resp.hovered() && !has_modal` để không ghi đè cursor trên menu/modal.

---

## Phần 3 — Dynamic Tabbed Sidebar Dock (`DockTabGroup`)

### 3.1. Mô hình dữ liệu mới ở L2 (`comp-egui-kit`)
File: [crates/components/comp-egui-kit/src/sidebar.rs](file:///home/huynhat/Projects/photon/crates/components/comp-egui-kit/src/sidebar.rs)

Bổ sung struct `DockTabGroup` và `TabbedSidebarDockState` (giữ nguyên `SidebarDockState` hiện tại để **không phá vỡ** `image-viewer` và `image-manager`):

```rust
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DockTabGroup {
    pub id: String,
    pub tabs: Vec<String>,
    pub active_tab: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TabbedSidebarDockState {
    pub groups: Vec<DockTabGroup>,
    pub collapsed: BTreeSet<String>,
    pub pinned: BTreeSet<String>,
    pub floating_groups: BTreeSet<String>,
    pub floating_rects: BTreeMap<String, [f32; 4]>,
    pub split_heights: BTreeMap<String, f32>,
    next_group_seq: u64,
}
```

#### Các phép toán thuần dữ liệu (có unit test đầy đủ):
- `move_tab_to_group(&mut self, tab_id: &str, target_group_id: &str, insert_idx: Option<usize>)`:
  - Rút `tab_id` khỏi nhóm cũ; nếu nhóm cũ rỗng thì tự động xóa nhóm cũ (và dọn `collapsed`/`split_heights` của nó).
  - Chèn `tab_id` vào `target_group_id` và đặt làm `active_tab`.
- `split_tab_to_new_group(&mut self, tab_id: &str, insert_group_idx: usize)`:
  - Rút `tab_id` khỏi nhóm cũ (chỉ thực hiện nếu nhóm cũ có `>= 2` tab hoặc đích khác vị trí hiện tại).
  - Tạo `DockTabGroup` mới với `id = format!("grp_{}", next_group_seq)` tại `insert_group_idx`.
- `reorder_tab_in_group(&mut self, group_id: &str, from: usize, to: usize)`.
- `move_group_step(&mut self, group_id: &str, delta: isize)`: đổi vị trí cả nhóm lên/xuống.
- `open_tab(&mut self, tab_id: &str, preferred_group_id: Option<&str>)`:
  - Nếu `tab_id` đã mở → focus vào tab đó (và mở rộng nếu nhóm đang collapse).
  - Nếu chưa mở → thêm vào `preferred_group_id` (hoặc nhóm đầu tiên, hoặc tạo nhóm mới nếu sidebar đang rỗng).
- `close_tab(&mut self, tab_id: &str)`: gỡ tab khỏi nhóm; xóa nhóm nếu rỗng.
- `closed_tabs(&self, all_panel_ids: &[&str]) -> Vec<&str>`: danh sách panel đang đóng để đổ vào nút `+` và menu `Window`.

### 3.2. Tương tác UI trên Tab Bar & Drop Zones (`comp-egui-kit/src/sidebar.rs`)
1. **Drag-and-Drop Tab**:
   - Giữ & kéo một tab trên thanh tab (`Sense::click_and_drag()`):
     - Hiển thị ghost badge nhỏ theo con trỏ mang tên tab đang kéo.
     - **Drop vào thanh tab của nhóm khác (hoặc cùng nhóm)**: vẽ vạch đứng highlight tại vị trí chèn → thả chuột để **gộp tab** hoặc **đổi thứ tự tab**.
     - **Drop vào vùng ranh giới trên/dưới giữa 2 nhóm (hoặc mép trên cùng / dưới cùng của sidebar)**: vẽ thanh ngang accent `3px` → thả chuột để **tách thành 1 nhóm (slot) xếp dọc mới** có splitter chiều cao riêng.
2. **Nút `+` (Add Tab) trên mỗi nhóm**:
   - Chỉ hiển thị khi còn ít nhất 1 panel đang đóng (`!closed_tabs.is_empty()`).
   - Click mở `popup_menu_with_options` liệt kê các panel đang đóng → bấm chọn để thêm ngay thành tab mới trong nhóm đó.
3. **Context Menu chuột phải trên từng Tab** *(thao tác chính xác, không phụ thuộc kéo-thả)*:
   - `Move Left` / `Move Right` (khi nhóm có `>= 2` tab)
   - `Move to Group Above` / `Move to Group Below`
   - `Split to New Group Above` / `Split to New Group Below`
   - `Float Tab` (tách riêng thành cửa sổ nổi)
   - `Close Tab`
4. **Splitter giữa các nhóm**:
   - Tái sử dụng `sidebar_seamless_splitter` hiện có cho mọi cặp nhóm liền kề `groups[i]` / `groups[i+1]` (không còn giới hạn 2 slot).

### 3.3. Đăng ký Panel Độc lập ở L3 (`editor-gui`)
Files:
- [crates/apps/image-editor/gui/src/ui_prefs.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/ui_prefs.rs)
- [crates/apps/image-editor/gui/src/components/right_panels.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/right_panels.rs)
- [crates/apps/image-editor/gui/src/components/top_bar.rs](file:///home/huynhat/Projects/photon/crates/apps/image-editor/gui/src/components/top_bar.rs)

#### Danh mục Panel ID chuẩn của Editor:
| Panel ID | Nhãn hiển thị | Nội dung |
| :--- | :--- | :--- |
| `"tool_options"` | Động theo tool (`Shape Options`, `Brush Options`, `Transform`…) | Chỉ chứa cấu hình của tool đang chọn (đã dọn sạch phần inspector). |
| `"properties"` | `Properties` | Context-sensitive Live Inspector: `Shape Properties` (khi chọn Vector Layer/Item), `Text Properties` (khi chọn Text Layer), `Adjustment Properties` (khi chọn Adjustment Layer), hoặc thông tin Layer cơ bản (X/Y/W/H). |
| `"history"` | `History` | Danh sách lịch sử Undo/Redo. |
| `"layers"` | `Layers` | Cây Layer + Blend/Opacity + Mask + thanh công cụ đáy. |

#### Layout mặc định (`default_right_dock()`):
- **Group 1**: `["tool_options", "properties", "history"]` (active: `"tool_options"`).
- **Group 2**: `["layers"]` (active: `"layers"`).
- Lưu tự động vào `ui_state.json` (tương thích migrate tự động từ `prefs.right_dock` cũ nếu file cũ chưa có `right_dock_groups`).
- Menu **`Window`**:
  - Toggle từng panel độc lập: `Tool Options`, `Properties`, `History`, `Layers` (tự động `open_tab` / `close_tab`).
  - Thêm mục **`Reset Workspace`** khôi phục layout mặc định 2 nhóm.

---

## Phần 4 — Thứ tự Triển khai & Kiểm chứng

### Giai đoạn A — Tool Rail Shape Flyout + Icons (nhanh, rủi ro thấp)
1. Thêm 5 icon SVG (`ShapeRect`, `ShapeEllipse`, `ShapePolygon`, `ShapeStar`, `ShapeLine`) + test `usvg` trong `comp-egui-kit/src/icons.rs`.
2. Cập nhật `tool_rail.rs` cho `grp-shape` flyout + `Shift+U` cycling + icon động.
3. Rút gọn `Shape Options` trong `right_panels.rs` (bỏ dropdown chọn loại hình).

### Giai đoạn B — Phân vai Select (`Move (V)` vs `Node Select (A)`)
1. Tách `Object Select` và `Node Select` trong `vector_transform_overlay.rs`.
2. Gắn `Object Select` cho `Move (V)` trên Vector Layer (hoặc flyout `A` nếu chọn Mô hình 1) + `Double-click` ↔ `Esc`.
3. Xác nhận `CursorIcon` và `ui-tree` semantic nodes chính xác, không leak cursor ra menu/modal.

### Giai đoạn C — Dynamic Tabbed Sidebar Dock (`DockTabGroup`)
1. Implement `DockTabGroup` + `TabbedSidebarDockState` + unit tests đầy đủ trong `comp-egui-kit/src/sidebar.rs`.
2. Implement drag-and-drop tab, drop-zone highlight, nút `+`, và context menu chuột phải trên tab trong `comp-egui-kit/src/sidebar.rs`.
3. Chuyển `EditorUiPrefs` + `right_panels.rs` + menu `Window` (`Reset Workspace`) sang `TabbedSidebarDockState` với 4 panel độc lập: `tool_options`, `properties`, `history`, `layers`.

### Tiêu chí Kiểm chứng (Verification)
- `cargo fmt --all -- --check`
- `python3 scripts/check_deps.py` (đảm bảo 6-crate boundary `0%` GUI leak)
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p comp-egui-kit` (unit test `TabbedSidebarDockState` & 5 icon SVG mới)
- `cargo test -p editor-gui` + `cargo test -p editor-core`
- Kiểm thử tương tác thực tế trên GUI (`just build editor`):
  - Ấn giữ / chuột phải / `Shift+U` trên nút `Shape` ở rail trái → đổi icon & loại hình mượt.
  - Vẽ `Rect` / `Star` → dùng `V` kéo 8 handle resize + smart handle → double-click sang `A` sửa Bézier node → `Esc` về `V`.
  - Kéo tab `Properties` tách thành nhóm riêng giữa `Tool Options` và `Layers`, kéo `History` gộp xuống `Layers`, đóng tab rồi bấm `+` mở lại, tắt mở lại app vẫn giữ nguyên bố cục, bấm `Window → Reset Workspace` về mặc định.

---

## Trạng thái triển khai (2026-12-04)

Plan đã hoàn tất trên `main` (`0.1.8-dev`), gồm 5 commit: A (shape flyout + 5 icon), B (Object/Node Select), C1 (dock state + context menu), C2 (tab DnD), C3 (audit-fix).

| Mục | Trạng thái | Ghi chú |
|---|---|---|
| 1.1–1.4 Shape flyout & tinh gọn Shape Options | ✅ | `tool_rail.rs`, `icons.rs`, `right_panels.rs`; giữ `EditorTool::Shape`, không đổi protocol |
| 2.1–2.2 Object/Node Select | ✅ | Mô hình 2 (`V` object, `A` node); helper dùng chung; cursor có guard `has_modal` |
| 3.1 State ops & unit test | ✅ | Bổ sung visual insert-slot cho `move_tab_to_group`; `split_tab_to_new_group` cũng xử lý tab đơn khi đích đổi slot |
| 3.2 DnD / `+` / context menu / splitter | ✅ | `+` chỉ hiện khi còn panel đóng; `Float Tab` tách đúng 1 tab; ghost + vạch chèn/tách |
| 3.3 Panel L3 & `Window` menu | ✅ | 4 panel độc lập; `Properties` context-sensitive (Vector/Text/Adjustment/layer info); migration `ui_state.json`; `Reset Workspace` |
| Verification tự động | ✅ | `just check` 4/4, `verify_phase9_editor.py`, unit tests, 6 screenshot `artifacts/visual_editor_*.png` |
| Verification tay trên WM | `[manual]` | hold/right-click/`Shift+U`, kéo handle `V` → double-click `A` → `Esc`, kéo-thả tab bằng chuột |
