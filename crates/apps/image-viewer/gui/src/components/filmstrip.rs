//! App-local virtualized horizontal Filmstrip (`O(visible_tiles)` via `ScrollArea::show_viewport`).
//!
//! Renders aspect-ratio-preserving thumbnails along the bottom of the Viewer, highlights the
//! active image by stable `ItemId`, emits `ViewerCommand::SelectIndex` on click, and publishes
//! semantic UI nodes strictly for visible tiles in the viewport.

use std::path::{Path, PathBuf};

use comp_egui_kit::{DesignTokens, Icon, ScaleState, active_palette, toolbar_icon_button};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use comp_image::quantize_thumbnail_bucket;
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Id, Margin, Order, Pos2, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};
use viewer_protocol::{LoadStatus, ViewerCommand, ViewerState};

use super::ViewerUiIntent;
use crate::thumbnail_coordinator::{DemandedTile, ThumbKey, ThumbTileState, ThumbnailCoordinator};
use crate::thumbnail_textures::ThumbnailTextureCache;

const OVERSCAN_TILES: usize = 3;
const TILE_SPACING: f32 = 6.0;

#[derive(Default)]
pub struct FilmstripViewState {
    pub last_scrolled_item_id: Option<u64>,
    pub last_viewport_range: [usize; 2],
    pub last_overscan_range: [usize; 2],
    pub last_ready_visible_count: usize,
    pub last_visible_paths: Vec<PathBuf>,
}

pub struct FilmstripRenderCtx<'a> {
    pub state: &'a ViewerState,
    pub scale: &'a ScaleState,
    pub strip_height_pt: u16,
    pub overlay: bool,
    pub overlay_rect: Option<Rect>,
    pub max_right_x: Option<f32>,
    pub coordinator: &'a mut ThumbnailCoordinator,
    pub tex_cache: &'a mut ThumbnailTextureCache,
    pub view_state: &'a mut FilmstripViewState,
}

pub fn filmstrip_overlay_rect(
    screen_rect: Rect,
    strip_height_pt: u16,
    status_bar_visible: bool,
    max_right_x: Option<f32>,
) -> Rect {
    filmstrip_overlay_rect_with_top(
        screen_rect,
        strip_height_pt,
        status_bar_visible,
        max_right_x,
        DesignTokens::TOOLBAR_HEIGHT,
    )
}

/// Same as [`filmstrip_overlay_rect`] with an explicit reserved top strip height (the toolbar may
/// grow when the user picks a larger icon preset).
pub fn filmstrip_overlay_rect_with_top(
    screen_rect: Rect,
    strip_height_pt: u16,
    status_bar_visible: bool,
    max_right_x: Option<f32>,
    top_inset_pt: f32,
) -> Rect {
    let panel_h = f32::from(strip_height_pt.clamp(64, 180));
    let bot_gap = if status_bar_visible {
        DesignTokens::STATUSBAR_HEIGHT
    } else {
        0.0
    };
    let bottom_y = (screen_rect.bottom() - bot_gap).max(screen_rect.top());
    let top_y = (bottom_y - panel_h).max(screen_rect.top() + top_inset_pt.max(0.0));
    let right_x = max_right_x
        .map_or(screen_rect.right(), |r| r.min(screen_rect.right()))
        .max((screen_rect.left() + 140.0).min(screen_rect.right()));
    Rect::from_min_max(
        Pos2::new(screen_rect.left(), top_y),
        Pos2::new(right_x, bottom_y),
    )
}

pub fn render_filmstrip_panel(
    ui: &mut Ui,
    strip: FilmstripRenderCtx<'_>,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ViewerUiIntent>,
) {
    let FilmstripRenderCtx {
        state,
        scale,
        strip_height_pt,
        overlay,
        overlay_rect,
        max_right_x,
        coordinator,
        tex_cache,
        view_state,
    } = strip;
    let ctx = ui.ctx().clone();
    let pal = active_palette(&ctx);
    let panel_h = f32::from(strip_height_pt.clamp(64, 180));
    let tile_h = (panel_h - 14.0).max(48.0);
    let tile_w = (tile_h * 1.15).round();
    let stride = tile_w + TILE_SPACING;
    let target_px = ((tile_w.max(tile_h)) * scale.effective_pixels_per_point)
        .round()
        .max(64.0) as u32;
    let bucket_px = quantize_thumbnail_bucket(target_px);
    let main_loading = state.load_status == LoadStatus::Loading;

    let fill = if overlay {
        pal.bg_surface.gamma_multiply(0.92)
    } else {
        pal.bg_surface
    };
    let frame = Frame::NONE
        .fill(fill)
        .inner_margin(Margin::symmetric(8, 6))
        .stroke(Stroke::new(1.0, pal.border));

    let mut render_body = |ui: &mut Ui| {
        let avail = ui.available_size();
        let rail_w = 24.0_f32;
        let gap = 6.0_f32;
        let strip_w = (avail.x - rail_w - gap).max(40.0);
        let strip_h = avail.y.max(tile_h);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                Vec2::new(strip_w, strip_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(Vec2::new(strip_w, strip_h));
                    ui.set_max_width(strip_w);
                    let n = state.playlist.len();
                    if n == 0 {
                        view_state.last_viewport_range = [0, 0];
                        view_state.last_overscan_range = [0, 0];
                        view_state.last_ready_visible_count = 0;
                        view_state.last_visible_paths.clear();
                        coordinator.sync_demanded(
                            state.collection_epoch,
                            bucket_px,
                            &[],
                            main_loading,
                        );
                        ui.centered_and_justified(|ui| {
                            ui.colored_label(pal.text_muted, "No images in current session");
                        });
                        return;
                    }

                    // Convert vertical mouse wheel inside the filmstrip into smooth horizontal scroll
                    // without affecting main-canvas zoom.
                    if ui.rect_contains_pointer(ui.max_rect()) {
                        let wheel_y = ctx.input(|i| i.smooth_scroll_delta.y);
                        if wheel_y.abs() > 0.1 {
                            ui.scroll_with_delta_animation(
                                Vec2::new(wheel_y, 0.0),
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                    }

                    let scroll = ScrollArea::horizontal()
                        .id_salt(("viewer_filmstrip_scroll", state.collection_epoch))
                        .auto_shrink([false, false]);

                    scroll.show_viewport(ui, |ui, viewport| {
                        let total_w = (n as f32) * stride - TILE_SPACING;
                        let (strip_rect, _) = ui.allocate_exact_size(
                            Vec2::new(total_w.max(tile_w), tile_h),
                            Sense::hover(),
                        );

                        // Auto-scroll newly selected active image into view once per selection change
                        // (never forcing scroll every frame if the user scrolls manually afterwards).
                        if state.active_item_id != view_state.last_scrolled_item_id {
                            view_state.last_scrolled_item_id = state.active_item_id;
                            if let Some(sel_idx) = state.current_index
                                && sel_idx < n
                            {
                                let sel_x0 = strip_rect.left() + (sel_idx as f32) * stride;
                                let sel_rect = Rect::from_min_size(
                                    Pos2::new(sel_x0, strip_rect.top()),
                                    Vec2::new(tile_w, tile_h),
                                );
                                ui.scroll_to_rect(sel_rect, None);
                            }
                        }

                        let first_vis =
                            ((viewport.min.x / stride).floor().max(0.0) as usize).min(n);
                        let last_vis =
                            (((viewport.max.x / stride).ceil().max(0.0) as usize) + 1).min(n);
                        let over_start = first_vis.saturating_sub(OVERSCAN_TILES);
                        let over_end = (last_vis + OVERSCAN_TILES).min(n);

                        view_state.last_viewport_range = [first_vis, last_vis];
                        view_state.last_overscan_range = [over_start, over_end];

                        let focus_idx = state
                            .current_index
                            .filter(|&idx| idx >= over_start && idx < over_end)
                            .unwrap_or((first_vis + last_vis) / 2);

                        let mut demanded = Vec::with_capacity(over_end.saturating_sub(over_start));
                        let mut visible_paths =
                            Vec::with_capacity(last_vis.saturating_sub(first_vis));
                        for (offset, path_str) in
                            state.playlist[over_start..over_end].iter().enumerate()
                        {
                            let idx = over_start + offset;
                            let pb = PathBuf::from(path_str);
                            let is_vis = idx >= first_vis && idx < last_vis;
                            if is_vis {
                                visible_paths.push(pb.clone());
                            }
                            demanded.push(DemandedTile {
                                path: pb,
                                is_visible: is_vis,
                                distance_from_focus: idx.abs_diff(focus_idx),
                            });
                        }
                        view_state.last_visible_paths = visible_paths;
                        coordinator.sync_demanded(
                            state.collection_epoch,
                            bucket_px,
                            &demanded,
                            main_loading,
                        );

                        let mut ready_visible = 0usize;
                        for idx in first_vis..last_vis {
                            let path_str = &state.playlist[idx];
                            let item_id =
                                state.item_ids.get(idx).copied().unwrap_or(idx as u64 + 1);
                            let is_selected = state
                                .active_item_id
                                .map_or(state.current_index == Some(idx), |aid| aid == item_id);

                            let x0 = strip_rect.left() + (idx as f32) * stride;
                            let tile_rect = Rect::from_min_size(
                                Pos2::new(x0, strip_rect.top()),
                                Vec2::new(tile_w, tile_h),
                            );
                            let tile_id = ui.make_persistent_id(("filmstrip_tile", item_id));
                            let resp = ui.interact(tile_rect, tile_id, Sense::click());

                            let bg_fill = if is_selected {
                                pal.bg_elevated
                            } else if resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_canvas
                            };
                            let border_stroke = if is_selected {
                                Stroke::new(2.0, pal.accent)
                            } else if resp.hovered() {
                                Stroke::new(1.0, pal.text_muted)
                            } else {
                                Stroke::new(1.0, pal.border)
                            };

                            let painter = ui.painter();
                            painter.rect_filled(tile_rect, CornerRadius::same(6), bg_fill);

                            let inner_img_rect = Rect::from_min_max(
                                Pos2::new(tile_rect.left() + 4.0, tile_rect.top() + 4.0),
                                Pos2::new(tile_rect.right() - 4.0, tile_rect.bottom() - 16.0),
                            );

                            let pb = Path::new(path_str);
                            let status_tag = match coordinator.tile_state(pb, bucket_px) {
                                ThumbTileState::Ready(decoded) => {
                                    let key = ThumbKey {
                                        path: pb.to_path_buf(),
                                        bucket_px,
                                    };
                                    if let Some((tex, [tw, th])) = tex_cache.get_or_try_upload(
                                        &ctx,
                                        &key,
                                        decoded,
                                        !main_loading,
                                    ) {
                                        ready_visible += 1;
                                        let fit_rect = aspect_fit_rect(inner_img_rect, tw, th);
                                        painter.image(
                                            tex.id(),
                                            fit_rect,
                                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                            Color32::WHITE,
                                        );
                                        "ready"
                                    } else {
                                        paint_placeholder(
                                            painter,
                                            inner_img_rect,
                                            pal.text_muted,
                                            "…",
                                        );
                                        "uploading"
                                    }
                                }
                                ThumbTileState::Loading => {
                                    paint_placeholder(painter, inner_img_rect, pal.text_muted, "…");
                                    "loading"
                                }
                                ThumbTileState::Error(code) => {
                                    paint_placeholder(painter, inner_img_rect, pal.danger, "!");
                                    code
                                }
                            };

                            // Short filename caption along bottom of tile
                            let short_name_owned = comp_open::VirtualEntryRef::parse(pb)
                                .map(|vr| vr.display_short_name())
                                .unwrap_or_else(|| {
                                    pb.file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(path_str)
                                        .to_owned()
                                });
                            let short_name = short_name_owned.as_str();
                            let truncated = truncate_label(short_name, 12);
                            painter.text(
                                Pos2::new(tile_rect.center().x, tile_rect.bottom() - 8.0),
                                Align2::CENTER_CENTER,
                                truncated,
                                FontId::proportional(10.5),
                                if is_selected {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                },
                            );

                            painter.rect_stroke(
                                tile_rect,
                                CornerRadius::same(6),
                                border_stroke,
                                StrokeKind::Inside,
                            );

                            let resp =
                                resp.on_hover_text(format!("[{}/{}] {short_name}", idx + 1, n));
                            if resp.clicked() {
                                if !is_selected {
                                    intents.push(ViewerUiIntent::Domain(
                                        ViewerCommand::SelectIndex { index: idx },
                                    ));
                                }
                                if state.view_mode == viewer_protocol::ViewerViewMode::Vertical {
                                    intents.push(ViewerUiIntent::ManhwaScrollToIndex(idx));
                                }
                            }

                            semantics.push(ViewportSemanticNode {
                                id: format!("filmstrip-tile-{idx}"),
                                role: "option".to_owned(),
                                label: short_name.to_owned(),
                                rect: Some(resp.rect),
                                enabled: true,
                                selected: is_selected,
                                visible: true,
                                value: Some(format!("item_id={item_id} status={status_tag}")),
                            });
                        }
                        view_state.last_ready_visible_count = ready_visible;
                    });
                },
            );

            // Dedicated non-scrolling right control rail (`Pin/Overlay` + `Close`) so
            // thumbnails and scrollbar never cover the mode toggle.
            let is_pinned = !overlay;
            let pin_icon = if is_pinned { Icon::Pin } else { Icon::PinOff };
            let pin_tip = if is_pinned {
                "Pinned below viewport (click to switch to Overlay mode)"
            } else {
                "Overlay mode (click to Pin below viewport)"
            };
            ui.vertical(|ui| {
                ui.set_min_width(rail_w);
                ui.spacing_mut().item_spacing.y = 2.0;
                let pin_btn = toolbar_icon_button(ui, pin_icon, is_pinned, true, pin_tip, 22.0);
                if pin_btn.clicked() {
                    intents.push(ViewerUiIntent::ToggleFilmstripOverlay);
                }
                semantics.push(ViewportSemanticNode {
                    id: "btn-filmstrip-pin-overlay".to_owned(),
                    role: "button".to_owned(),
                    label: if is_pinned {
                        "Filmstrip Pinned".to_owned()
                    } else {
                        "Filmstrip Overlay".to_owned()
                    },
                    rect: Some(pin_btn.rect),
                    enabled: true,
                    selected: is_pinned,
                    visible: true,
                    value: Some(if is_pinned { "pinned" } else { "overlay" }.to_owned()),
                });
                let close_btn =
                    toolbar_icon_button(ui, Icon::Close, false, true, "Hide filmstrip (F)", 22.0);
                if close_btn.clicked() {
                    intents.push(ViewerUiIntent::ToggleFilmstrip);
                }
            });
        });
    };

    let region_resp = if overlay {
        let ov_rect = overlay_rect.unwrap_or_else(|| {
            filmstrip_overlay_rect(ctx.content_rect(), strip_height_pt, true, max_right_x)
        });
        let area_resp = egui::Area::new(Id::unique("viewer_filmstrip_overlay"))
            // Keep overlay filmstrip above the central canvas (Background) while strictly below
            // Order::Middle floating sidebar panels, toolbar, status bar, and modal scrims.
            .order(Order::Background)
            .fixed_pos(ov_rect.min)
            .constrain(false)
            .movable(false)
            .show(&ctx, |ui| {
                frame.show(ui, |ui| {
                    let inner_w = (ov_rect.width() - 18.0).max(40.0);
                    let inner_h = (ov_rect.height() - 14.0).max(36.0);
                    ui.set_min_size(Vec2::new(inner_w, inner_h));
                    ui.set_max_size(Vec2::new(inner_w, inner_h));
                    render_body(ui);
                });
            });
        ctx.move_to_top(area_resp.response.layer_id);
        area_resp.response
    } else {
        let panel_resp = egui::Panel::bottom("viewer_filmstrip")
            .exact_size(panel_h)
            .frame(Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                let full_rect = ui.max_rect();
                let target_right = max_right_x
                    .map_or(full_rect.right(), |r| r.min(full_rect.right()))
                    .max((full_rect.left() + 140.0).min(full_rect.right()));
                let card_w = (target_right - full_rect.left()).max(40.0);
                let mut inner_resp = None;
                ui.allocate_ui_with_layout(
                    Vec2::new(card_w, full_rect.height()),
                    egui::Layout::left_to_right(egui::Align::TOP),
                    |ui| {
                        let fr = frame.show(ui, |ui| {
                            let inner_w = (card_w - 18.0).max(40.0);
                            let inner_h = (full_rect.height() - 14.0).max(36.0);
                            ui.set_min_size(Vec2::new(inner_w, inner_h));
                            ui.set_max_size(Vec2::new(inner_w, inner_h));
                            render_body(ui);
                        });
                        inner_resp = Some(fr.response);
                    },
                );
                inner_resp
            });
        panel_resp.inner.unwrap_or(panel_resp.response)
    };

    semantics.record_response(
        "filmstrip-panel",
        "region",
        "Thumbnail Filmstrip",
        &region_resp,
        true,
        Some(format!(
            "items={} visible={}..{} bucket={}px overlay={overlay}",
            state.playlist.len(),
            view_state.last_viewport_range[0],
            view_state.last_viewport_range[1],
            bucket_px
        )),
    );
}

pub fn aspect_fit_rect(bounds: Rect, width: u32, height: u32) -> Rect {
    if width == 0 || height == 0 || bounds.width() <= 1.0 || bounds.height() <= 1.0 {
        return bounds;
    }
    let scale = (bounds.width() / (width as f32)).min(bounds.height() / (height as f32));
    let w = (width as f32) * scale;
    let h = (height as f32) * scale;
    Rect::from_center_size(bounds.center(), Vec2::new(w, h))
}

fn paint_placeholder(painter: &egui::Painter, rect: Rect, color: Color32, symbol: &str) {
    painter.rect_filled(rect, CornerRadius::same(4), color.gamma_multiply(0.10));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        symbol,
        FontId::proportional(14.0),
        color,
    );
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = s.chars().take(keep).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_fit_rect_preserves_panorama_and_portrait_aspect_ratios() {
        let box_r = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(80.0, 60.0));
        let wide = aspect_fit_rect(box_r, 400, 100);
        assert!((wide.width() - 80.0).abs() < 1e-3);
        assert!((wide.height() - 20.0).abs() < 1e-3);

        let tall = aspect_fit_rect(box_r, 100, 300);
        assert!((tall.height() - 60.0).abs() < 1e-3);
        assert!((tall.width() - 20.0).abs() < 1e-3);

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let ov = filmstrip_overlay_rect(screen, 96, true, None);
        assert!((ov.bottom() - (700.0 - DesignTokens::STATUSBAR_HEIGHT)).abs() < 1e-3);
        assert!((ov.height() - 96.0).abs() < 1e-3);
        assert!((ov.right() - 1000.0).abs() < 1e-3);

        let ov_shrunk = filmstrip_overlay_rect(screen, 96, true, Some(724.0));
        assert!((ov_shrunk.right() - 724.0).abs() < 1e-3);
        assert!((ov_shrunk.width() - 724.0).abs() < 1e-3);
    }

    #[test]
    fn filmstrip_pin_overlay_button_renders_inside_shrunk_bounds_and_emits_toggle() {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let ctx = egui::Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let state = ViewerState::default();
        let probe = comp_egui_kit::PlatformDpiProbe::detect_host();
        let scale = comp_egui_kit::resolve_scale_state(&probe, Some(1.0), 100, 100);
        let gate = viewer_core::io_admission::VolumeIoGate::new(
            viewer_protocol::IoPolicyConfig::default(),
        );
        let mut coord = ThumbnailCoordinator::new(
            rt.handle().clone(),
            gate,
            comp_image::DecodeLimits::default(),
            true,
            8 * 1024 * 1024,
            std::sync::Arc::new(|| {}),
        );
        let mut tex_cache = ThumbnailTextureCache::new(4 * 1024 * 1024);
        let mut view_state = FilmstripViewState::default();
        let mut semantics = SemanticCollector::default();
        let mut intents = Vec::new();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let ov = filmstrip_overlay_rect(screen, 96, true, Some(710.0));

        let mut btn_rect = Rect::NOTHING;
        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    semantics.clear();
                    render_filmstrip_panel(
                        ui,
                        FilmstripRenderCtx {
                            state: &state,
                            scale: &scale,
                            strip_height_pt: 96,
                            overlay: true,
                            overlay_rect: Some(ov),
                            max_right_x: Some(710.0),
                            coordinator: &mut coord,
                            tex_cache: &mut tex_cache,
                            view_state: &mut view_state,
                        },
                        &mut semantics,
                        &mut intents,
                    );
                    let pin_node = semantics
                        .nodes()
                        .iter()
                        .find(|n| n.id == "btn-filmstrip-pin-overlay")
                        .expect("missing btn-filmstrip-pin-overlay semantic node");
                    btn_rect = pin_node.rect.expect("button rect");
                    assert!(btn_rect.right() <= 710.0 + 1e-3);
                    assert!(ov.contains_rect(btn_rect));
                },
            );
            out.textures_delta.clear();
        }

        let click_pos = btn_rect.center();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(click_pos),
                    egui::Event::PointerButton {
                        pos: click_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                semantics.clear();
                render_filmstrip_panel(
                    ui,
                    FilmstripRenderCtx {
                        state: &state,
                        scale: &scale,
                        strip_height_pt: 96,
                        overlay: true,
                        overlay_rect: Some(ov),
                        max_right_x: Some(710.0),
                        coordinator: &mut coord,
                        tex_cache: &mut tex_cache,
                        view_state: &mut view_state,
                    },
                    &mut semantics,
                    &mut intents,
                );
            },
        );
        out.textures_delta.clear();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                semantics.clear();
                render_filmstrip_panel(
                    ui,
                    FilmstripRenderCtx {
                        state: &state,
                        scale: &scale,
                        strip_height_pt: 96,
                        overlay: true,
                        overlay_rect: Some(ov),
                        max_right_x: Some(710.0),
                        coordinator: &mut coord,
                        tex_cache: &mut tex_cache,
                        view_state: &mut view_state,
                    },
                    &mut semantics,
                    &mut intents,
                );
            },
        );
        out.textures_delta.clear();
        assert!(
            intents
                .iter()
                .any(|i| matches!(i, ViewerUiIntent::ToggleFilmstripOverlay))
        );

        // Also verify Pinned (`overlay = false`) mode shrinks to `max_right_x` and renders
        // `btn-filmstrip-pin-overlay` inside the shrunk panel bounds.
        intents.clear();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                semantics.clear();
                render_filmstrip_panel(
                    ui,
                    FilmstripRenderCtx {
                        state: &state,
                        scale: &scale,
                        strip_height_pt: 96,
                        overlay: false,
                        overlay_rect: None,
                        max_right_x: Some(710.0),
                        coordinator: &mut coord,
                        tex_cache: &mut tex_cache,
                        view_state: &mut view_state,
                    },
                    &mut semantics,
                    &mut intents,
                );
                let strip_node = semantics
                    .nodes()
                    .iter()
                    .find(|n| n.id == "filmstrip-panel")
                    .expect("missing filmstrip-panel semantic node");
                let strip_r = strip_node.rect.expect("filmstrip rect");
                assert!(
                    strip_r.right() <= 710.0 + 1e-3,
                    "pinned filmstrip should shrink to 710.0, got {strip_r:?}"
                );
                let pin_node = semantics
                    .nodes()
                    .iter()
                    .find(|n| n.id == "btn-filmstrip-pin-overlay")
                    .expect("missing btn-filmstrip-pin-overlay in pinned mode");
                let pin_r = pin_node.rect.expect("pinned button rect");
                assert!(strip_r.contains_rect(pin_r));
                assert!(pin_r.right() <= 710.0 + 1e-3);
            },
        );
        out.textures_delta.clear();
        coord.shutdown();
    }
}
