# Plan — Cỡ icon, Vị trí Toolbar & HUD cho Photon Viewer

> **Trạng thái**: **Phase 1 §3.1 + §3.2 ĐÃ triển khai** (cỡ icon 4 preset + metrics chung) cùng
> **vòng "Spring layout"** (bỏ canh lề Left/Center/Right + bỏ pin `Open File` bên trái; thêm
> `Spring` co giãn và `View Mode Group`); §3.3–§3.4 (Bottom/HUD, placement) **chưa triển khai**.
> **Phạm vi**: `crates/apps/image-viewer/*` (chỉ Viewer). Không đổi Manager/Editor.
> **Mục tiêu**: tuỳ chọn tăng/giảm cỡ icon toàn toolbar Viewer; tuỳ chọn vị trí toolbar
> (`Top | Bottom | HUD`) và HUD dạng thanh công cụ nổi kiểu thanh docs, có auto-hide.

---

## 1. Hiện trạng liên quan

| Vùng | File / dòng | Ghi nhận |
|---|---|---|
| Toolbar | `gui/src/components/top_bar.rs` — `render_top_bar`, `render_toolbar_btn`, `ToolbarMetrics` | Toolbar là `egui::Area` id `viewer_toolbar`, `Order::Middle`, nhận `zone` + `ToolbarMetrics` từ `main.rs`; strip chạy trái→phải theo `quick_actions.active` (`Separator` cắt nhóm, `Spring` hút chỗ trống), `Settings` luôn sát mép phải, overflow `...` cuối strip |
| Overflow | `top_bar.rs` — `resolve_toolbar_overflow_count_with`, `fixed_slot_width` | Width math theo `ToolbarMetrics.button_side`; separator không tính xuyên qua `Spring` |
| Vị trí / fit | `gui/src/main.rs` — `top_zone`, `fit_top_inset_pt`, auto-hide, `viewer_startup_chrome_size_with_toolbar_pt` | Không còn hardcode `DesignTokens::TOOLBAR_HEIGHT` trong luồng render; đều dùng `metrics.bar_height` |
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
2. **Durable config**: đã ship dạng `appearance.toolbar_icon_size: ToolbarIconSize`
   (`compact | default | large | x_large` → 20/24/28/32 pt, mặc định `default`);
   `ui_state.json` không đổi. `#[serde(default)]` + `sanitized()` bảo đảm config cũ vẫn load.
   Nếu sau này cần `placement`/`hud_*` thì mở rộng thành `appearance.toolbar: ToolbarConfig`
   (giữ `#[serde(alias)]` cho `toolbar_icon_size`).
3. **Một toolbar duy nhất**: HUD tái dùng `render_top_bar` và `Area` id `viewer_toolbar`;
   chỉ đổi `zone`, không tạo component/action/semantics thứ hai.
4. **Một metrics helper**: thay các hardcode `TOOLBAR_HEIGHT` bằng `toolbar_metrics(prefs)`.
5. **Một visibility resolver**: tách rule docked (theo ảnh che) và HUD (theo pointer/timer).
6. **Mặc định không đổi UI cũ**: `Default 24` (bar 36–38 pt như cũ), `Top`, `HUD AutoHide/TopCenter/900 ms`, info chip off.
7. **Spring thay cho canh lề toàn cục**: `QuickToolbarAlign` (`Left | Center | Right`) và
   `show_left_open` đã **bỏ**; `Open File` thành quick action bình thường. Vị trí do
   `Spring` quyết định (nhiều spring được; spring ở ranh giới/liền nhau bị `sanitized()` gộp).
   Config cũ tự migrate: `left` → không spring, `center`/`right` → chèn 1 spring trước cụm
   tiện ích cuối. `View Mode Group` gom `Single | Manhwa | Dual | Reader Options` (vẫn giữ id lẻ).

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
- [x] `viewer-protocol/config.rs`: `ToolbarIconSize` (4 preset) + `appearance.toolbar_icon_size`
  (`#[serde(default)]`); `ToolbarConfig`/`placement`/`hud_*` **hoãn** sang Phase 2.
- [x] `gui/src/ui_prefs.rs`: mirror `toolbar_icon_size` vào `ViewerUiPrefs`.
- [x] Cập nhật **4 điểm**:
  - `from_config_and_state`
  - `sync_into_config_and_save`
  - `draft_differs_from_live`
  - `commit_viewer_draft`
- [x] Cải thiện chống drift: helper `apply_appearance_to(&self, cfg)` dùng chung cho
  `sync_into_config_and_save` + `normalized_viewer_cfg`; test dirty/Cancel cho từng field.

### 3.2 Toolbar metrics & size  —  **DONE**
- [x] `top_bar.rs`: `ToolbarMetrics::from_icon_size(ToolbarIconSize)` trả `button_side`,
  `bar_height`, `gap`, `sep_w`, `sep_h`, `h_pad`, `v_pad`;
  `bar_height = max(DesignTokens::TOOLBAR_HEIGHT, button_side + 8)` (36 cho 20/24/28, 42 cho 32).
- [x] `render_toolbar_btn`, `fixed_slot_width`, `resolve_toolbar_overflow_count_with`,
  nút overflow `...` nhận metrics.
- [x] `main.rs`: `top_zone`, `fit_top_inset_pt`, strip top clamp, sidebar `top_inset`,
  `viewer_startup_chrome_size_with_toolbar_pt`, `filmstrip_overlay_rect_with_top` đều dùng
  `metrics.bar_height`.
- [ ] Tuỳ chọn: đồng bộ 2 nút `22.0` trong `filmstrip.rs` (pin/close) nếu muốn toàn bộ icon toolbar-like.

### 3.3 Placement — **DONE (2026-12-01)**
- [x] `Top`: giữ nguyên hành vi.
- [x] `Bottom`: zone ngay trên `status_zone`; overflow & popover tự lật lên trên qua `trigger_rect`;
  fit inset dưới = status + toolbar.
- [x] `Hud`: zone overlay (`ToolbarPlacement::Hud`) 6 preset anchor.
- [x] Không hỗ trợ Left/Right dọc trong MVP (chi phí layout cao, ít giá trị).

### 3.4 Settings UI
- [x] Tab Appearance → **Icons & Graphics** → `ComboBox` **Toolbar Icon Size** (4 preset,
  semantic id `select-toolbar-icon-size`).
- [x] Tab Quick Actions: bỏ **Toolbar Position** (`Float Left | Center | Right`) và
  **Left Open Button**; thêm mục organizer `View Mode Group` + `Spring (push right)`
  (spring repeatable).
- [x] Phần còn lại của section **Toolbar** (placement/HUD) Phase 2:
  - `ComboBox` **Toolbar Icon Size** (Appearance).
  - `segmented_control` **[Top | Bottom | HUD]**.
  - Khi `HUD`: `ComboBox` **HUD Anchor** (6), `segmented_control` **[Always | Auto-hide]**,
    `labeled_scrubber` **Auto-hide Delay**, `setting_toggle_row` **HUD Info Chip**.
  - Row HUD `disabled` khi placement khác HUD (`ui.add_enabled_ui`).
- [x] Staged draft + `Restore Default --- OK | Cancel | Apply`.
- [x] Test unit `toolbar_hud_draft_differs_applies_and_restores_defaults` + `hud_zone_never_collides_with_filmstrip_status_sidebar_or_edge_nav`.

---

## 4. Phase 2 — HUD overlay & tương tác — **DONE (2026-12-01)**

- [x] `render_top_bar` nhận `zone` HUD trong canvas + `hud_info_chip`; giữ id `viewer_toolbar`.
- [x] Visibility resolver:
  ```text
  Top/Bottom: visible = !img_overlaps || hovered || overflow_open || dialog_open
  HUD AutoHide: visible = hud_near_anchor || bar_popups_open || reveal_active
  HUD Always: visible = true
  ```
- [x] State: `hud_reveal_until` (`Ctrl+Shift+T`), chỉ `request_repaint_after` đến deadline khi timer chạy; khi ẩn → **0 idle repaint**.
- [x] Pointer: docked bar chặn cả strip; HUD chỉ chặn rect pill thực (`tb_layout.zone`), không chặn vùng margin hay `top_zone` cũ.
- [x] Collision: `compute_toolbar_zone` tránh `overlay_filmstrip_rect`, `status_zone`, `docked_sidebar_rect` và `edge_nav_max_bottom_y`.
- [x] Dialog `Foreground` phủ HUD; fullscreen/Escape không đổi.
- [x] Phím tắt `Ctrl+Shift+T` reveal HUD theo `hud_auto_hide_ms`; không đổi placement.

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
