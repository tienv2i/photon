# Plan — Cỡ icon, Vị trí Toolbar & HUD cho Photon Viewer

> **Trạng thái**: Plan đã duyệt hướng, **chưa triển khai**.
> **Phạm vi**: `crates/apps/image-viewer/*` (chỉ Viewer). Không đổi Manager/Editor.
> **Mục tiêu**: tuỳ chọn tăng/giảm cỡ icon toàn toolbar Viewer; tuỳ chọn vị trí toolbar
> (`Top | Bottom | HUD`) và HUD dạng thanh công cụ nổi kiểu thanh docs, có auto-hide.

---

## 1. Hiện trạng liên quan

| Vùng | File / dòng | Ghi nhận |
|---|---|---|
| Toolbar | `gui/src/components/top_bar.rs` — `render_top_bar` 752, `render_toolbar_btn` 700, `TOOLBAR_BTN_SIZE = 24.0` 19 | Toolbar là `egui::Area` id `viewer_toolbar`, `Order::Middle`, nhận `zone` từ `main.rs`; gồm left Open, center Quick Action groups, right Settings, overflow `...` |
| Overflow | `top_bar.rs` — `resolve_toolbar_overflow_count` 283–340, `center_cluster_width` ~886 | Width math dùng cứng `TOOLBAR_BTN_SIZE`; phải truyền size động |
| Vị trí / fit | `gui/src/main.rs` — `top_zone` 1514, fit inset 2213, auto-hide 2260–2279, test insets 3487–3515 | `DesignTokens::TOOLBAR_HEIGHT` hardcode nhiều nơi; tăng cỡ nút phải cập nhật đồng bộ |
| Auto-hide | `main.rs` 2260–2279 | `top_visible = !img_overlaps_top \|\| top_hovered \|\| overflow_open \|\| reader_options_open \|\| workspace_menu_open \|\| any_dialog_open` |
| Config | `viewer-protocol/src/config.rs` — `AppearanceConfig` 332–374, `ViewerConfig` 783–860, `sanitized` 825–859 | `AppearanceConfig` chứa theme/scale/icon/graphics; settings Appearance dùng nó |
| Prefs | `gui/src/ui_prefs.rs` — `ViewerUiPrefs` 17–45, `from_config_and_state` 53–117, `sync_into_config_and_save` 177–193 | `sync_into_config_and_save` **rebuild toàn bộ `AppearanceConfig`** từ danh sách field cố định |
| Settings | `gui/src/components/settings_dialog.rs` — tabs 108–113, Appearance 224–426, `Icons & Graphics` 410–418 | Draft staged: `draft_differs_from_live` 36–55, `commit_viewer_draft` 57–74, `DialogFooterSpec` 210–211 |
| Popover | `main.rs` 2476–2634 | `Appearance & Settings` popover dùng intent live; modal Settings là nơi staged draft |
| HUD | — | **Chưa có HUD**. Gần nhất là status bar (`components/status_bar.rs`) và overlay filmstrip/drop/edge-nav |

---

## 2. Quyết định thiết kế

1. **Một nguồn settings duy nhất**: controls mới nằm trong **modal Settings → tab Appearance**;
   popover `Appearance & Settings` giữ nguyên `Settings…`, không thêm toggle live để tránh hai đường ghi config.
2. **Durable config**: thêm `appearance.toolbar: ToolbarConfig` vào `AppearanceConfig`;
   `ui_state.json` không đổi. `#[serde(default)]` + `sanitized()` bảo đảm config cũ vẫn load.
3. **Một toolbar duy nhất**: HUD tái dùng `render_top_bar` và `Area` id `viewer_toolbar`;
   chỉ đổi `zone`, không tạo component/action/semantics thứ hai.
4. **Một metrics helper**: thay các hardcode `TOOLBAR_HEIGHT` bằng `toolbar_metrics(prefs)`.
5. **Một visibility resolver**: tách rule docked (theo ảnh che) và HUD (theo pointer/timer).
6. **Mặc định không đổi UI cũ**: `Default 24`, `Top`, `HUD AutoHide/TopCenter/900 ms`, info chip off.

### Cấu hình đề xuất

```rust
pub struct ToolbarConfig {
    pub icon_size: ToolbarIconSize,     // Compact 20 | Default 24 | Large 28 | XLarge 32 (pt)
    pub placement: ToolbarPlacement,    // Top | Bottom | Hud
    pub hud_anchor: HudAnchor,          // TopCenter | TopLeft | TopRight | BottomCenter | BottomLeft | BottomRight
    pub hud_visibility: HudVisibility,  // Always | AutoHide
    pub hud_auto_hide_ms: u16,          // 300..=5000, default 900
    pub hud_show_info_chip: bool,       // filename · zoom %, default false
}
```

- Preset là **button size (pt)**; L2 `sized_button` suy ra icon side = `0.56 × size`, clamp `11..22`
  → `11.2 / 13.4 / 15.7 / 17.9 pt`.
- Nếu cần icon side lớn hơn 22 pt, mở phase L2 riêng (API `icon_side` độc lập), commit
  `photon-framework` trước rồi sync `Cargo.lock`.
- `hud_auto_hide_ms` clamp trong `ViewerConfig::sanitized()`.

---

## 3. Phase 1 — Cỡ icon + Docked Top/Bottom

### 3.1 Config & prefs
- [ ] `viewer-protocol/config.rs`: thêm enum + `ToolbarConfig` + field `appearance.toolbar`,
  `Default`, `sanitized()` clamp delay.
- [ ] `gui/src/ui_prefs.rs`: mirror `icon_size`, `placement`, `hud_*` vào `ViewerUiPrefs`.
- [ ] Cập nhật **4 điểm**:
  - `from_config_and_state`
  - `sync_into_config_and_save`
  - `draft_differs_from_live`
  - `commit_viewer_draft`
- [ ] Cải thiện chống drift: helper `apply_appearance_to(&self, cfg)` dùng chung cho
  `sync_into_config_and_save` + `normalized_viewer_cfg`; test dirty/Cancel cho từng field.

### 3.2 Toolbar metrics & size
- [ ] `top_bar.rs`: `toolbar_metrics()` trả `button_side`, `bar_height`, `gap`, `sep`;
  `bar_height = max(DesignTokens::TOOLBAR_HEIGHT, button_side + 2×padding)`.
- [ ] `render_toolbar_btn`, `center_cluster_width`, `resolve_toolbar_overflow_count`,
  nút overflow `...` nhận `button_side`.
- [ ] `main.rs`: thay `TOOLBAR_HEIGHT` tại `top_zone`, fit inset, auto-hide overlap,
  min-window/fit tests bằng `toolbar_metrics`.
- [ ] Tuỳ chọn: đồng bộ 2 nút `22.0` trong `filmstrip.rs` (pin/close) nếu muốn toàn bộ icon toolbar-like.

### 3.3 Placement
- [ ] `Top`: giữ nguyên hành vi.
- [ ] `Bottom`: zone ngay trên `status_zone`; overflow popover mở **lên trên**;
  fit inset dưới = status + toolbar.
- [ ] `Hud`: dùng zone overlay (Phase 2); Phase 1 có thể render như TopCenter cố định.
- [ ] Không hỗ trợ Left/Right dọc trong MVP (chi phí layout cao, ít giá trị).

### 3.4 Settings UI
- [ ] Tab Appearance, section **Toolbar**:
  - `ComboBox` **Toolbar Size** (4 preset).
  - `segmented_control` **[Top | Bottom | HUD]**.
  - Khi `HUD`: `ComboBox` **HUD Anchor** (6), `segmented_control` **[Always | Auto-hide]**,
    `labeled_scrubber` **Auto-hide Delay**, `setting_toggle_row` **Info Chip**.
  - Row HUD `disabled` khi placement khác HUD.
- [ ] Staged draft + `Restore Default --- OK | Cancel | Apply` như hiện tại.
- [ ] Semantic id cho từng row mới để `ui-tree` kiểm chứng.

---

## 4. Phase 2 — HUD overlay & tương tác

- [ ] `render_top_bar` nhận `zone` HUD trong canvas; giữ id `viewer_toolbar`.
- [ ] Visibility resolver:
  ```text
  Top/Bottom: visible = !img_overlaps || hovered || overflow_open || dialog_open
  HUD AutoHide: visible = pointer_near_anchor || overflow_open || dialog_open
  HUD Always: visible = true
  ```
- [ ] State: `hud_revealed`, `hud_hovered`, `hud_hide_at`.
  Chỉ `request_repaint_after` khi timer chạy; khi ẩn hoàn toàn → **0 idle repaint**.
- [ ] Pointer: docked bar chặn cả strip; HUD chỉ chặn rect pill.
  `block_canvas_pointer` dùng rect thực, không dùng `top_zone`.
- [ ] Collision: clamp HUD tránh `filmstrip_overlay_rect`, `status_zone`, edge-nav zones;
  bottom-center đụng filmstrip thì nâng lên.
- [ ] Dialog `Foreground` phủ HUD; fullscreen/Escape không đổi.
- [ ] Tuỳ chọn `Ctrl+Shift+T` chỉ reveal HUD; không đổi placement.

---

## 5. Rủi ro & cách chặn

| Rủi ro | Cách chặn |
|---|---|
| Mất setting khi Apply do rebuild `AppearanceConfig` | Thêm `toolbar` vào literal rebuild hoặc helper mapping dùng chung |
| Apply không bật / Cancel không phục hồi | Test từng field trong `draft_differs_from_live` + `commit_viewer_draft` |
| Toolbar cao hơn làm lệch fit/AutoFit/min-window | `toolbar_metrics` dùng chung; golden test preset Default không đổi |
| Overflow cắt nút | Test 4 preset × 3 placement; width math dùng `button_side` |
| HUD che filmstrip/edge-nav | Geometry clamp + unit test giao rect |
| HUD gây repaint liên tục | Timer + chỉ repaint khi trạng thái đổi |
| Icon side L2 cap 22 pt | Ghi rõ preset; phase L2 riêng nếu cần lớn hơn |
| Thao tác WM thủ công | Dùng debug screenshot/ui-tree; phần cần tay ghi `[manual]`, không workaround |

---

## 6. Acceptance criteria

1. `just check` PASS; `just build viewer --with-headless` PASS.
2. Config cũ load đúng default; JSON mới có `appearance.toolbar`; `sanitized` clamp delay.
3. Settings: đổi từng field → Apply bật; Cancel phục hồi; Restore Default về
   `Default/Top/AutoHide/TopCenter/900 ms`.
4. Overflow: 4 preset × 3 placement không cắt nút; `...` đúng.
5. HUD: không giao filmstrip/status/edge-nav; pan/zoom ngoài HUD hoạt động; idle `0` repaint.
6. Screenshot `[auto]` 1920×988 & 1200×775, Dark/Light, 4 size × 3 placement.
7. `verify_phase6_ux_reader_modes.py`, `verify_phase8_containers_and_streaming.py`,
   `verify_e2e_and_bench.py` PASS.

---

## 7. Phase sau (không thuộc plan này)
- L2 `comp-egui-kit`: API/token cho `icon_side` độc lập, bỏ cap 22 pt (nếu cần icon lớn hơn).
- Docked Left/Right dọc cho toolbar.
- HUD performance/debug (FPS, frame time) — hiện chưa có đo frame interval.
