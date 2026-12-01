//! Shared HSV Color Picker modal dialog (`color_picker_dialog`) featuring a smooth color wheel,
//! brightness/value bar, `#RRGGBB` hex input, R/G/B channels, studio swatches, and optional XDG
//! Portal screen eyedropper (`PickColor`).

use egui::ecolor::Hsva;
use egui::{
    Color32, ColorImage, Context, CornerRadius, Frame, Id, Margin, Order, Pos2, Rect, Sense,
    Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Vec2, Window,
};

use super::PendingDialog;
use super::custom::{DialogAction, DialogFooterSpec, dialog_footer};
use crate::icons::Icon;
use crate::theme::{DesignTokens, active_palette};
use crate::widgets::{ButtonVariant, sized_button};

#[derive(Debug, Clone, Copy, Default)]
pub struct ColorPickerOutcome {
    pub open: bool,
    pub applied: bool,
    pub rgb: [u8; 3],
}

#[derive(Clone)]
struct ColorPickerState {
    orig_rgb: [u8; 3],
    hsv: [f32; 3],
    hex_text: String,
    notice: Option<String>,
    eyedropper: PendingDialog<Option<[u8; 3]>>,
    wheel_cache: Option<(u32, TextureHandle)>,
    vbar_cache: Option<(u32, TextureHandle)>,
}

fn rgb_to_hsv(rgb: [u8; 3]) -> [f32; 3] {
    let hsva = Hsva::from_srgb(rgb);
    [hsva.h, hsva.s, hsva.v]
}

fn hsv_to_rgb(hsv: [f32; 3]) -> [u8; 3] {
    Hsva::new(
        hsv[0].rem_euclid(1.0),
        hsv[1].clamp(0.0, 1.0),
        hsv[2].clamp(0.0, 1.0),
        1.0,
    )
    .to_srgb()
}

fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

fn parse_hex(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

fn build_wheel_image(size: usize, val: f32) -> ColorImage {
    let mut pixels = vec![Color32::TRANSPARENT; size * size];
    let center = (size as f32 - 1.0) * 0.5;
    let radius = (size as f32) * 0.5 - 1.5;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - center) / radius;
            let dy = (y as f32 - center) / radius;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= 1.03 {
                let sat = dist.clamp(0.0, 1.0);
                let mut angle = dy.atan2(dx) / std::f32::consts::TAU;
                if angle < 0.0 {
                    angle += 1.0;
                }
                let [r, g, b] = Hsva::new(angle, sat, val.clamp(0.0, 1.0), 1.0).to_srgb();
                let alpha = if dist <= 0.985 {
                    255
                } else {
                    (((1.03 - dist) / 0.045).clamp(0.0, 1.0) * 255.0).round() as u8
                };
                pixels[y * size + x] = Color32::from_rgba_unmultiplied(r, g, b, alpha);
            }
        }
    }
    ColorImage::new([size, size], pixels)
}

fn build_value_bar_image(w: usize, h: usize, hue: f32, sat: f32) -> ColorImage {
    let mut pixels = vec![Color32::BLACK; w * h];
    for y in 0..h {
        let v = 1.0 - (y as f32 / (h.saturating_sub(1).max(1)) as f32);
        let [r, g, b] = Hsva::new(hue, sat, v, 1.0).to_srgb();
        let c = Color32::from_rgb(r, g, b);
        for x in 0..w {
            pixels[y * w + x] = c;
        }
    }
    ColorImage::new([w, h], pixels)
}

/// Interactive HSV Color Picker modal rendered cleanly above existing settings dialogs
/// (`Order::Tooltip`) with color wheel, brightness/value bar, `#RRGGBB` hex input, R/G/B
/// channels, studio swatches, and XDG Portal eyedropper (`Pick`).
pub fn color_picker_dialog(
    ctx: &Context,
    id_salt: &str,
    open: &mut bool,
    rgb: &mut [u8; 3],
) -> ColorPickerOutcome {
    let state_id = Id::unique(("photon_color_picker_state", id_salt));
    if !*open {
        ctx.data_mut(|d| {
            d.remove::<ColorPickerState>(state_id);
        });
        return ColorPickerOutcome {
            open: false,
            applied: false,
            rgb: *rgb,
        };
    }

    let mut st = ctx
        .data_mut(|d| d.get_temp::<ColorPickerState>(state_id))
        .unwrap_or_else(|| ColorPickerState {
            orig_rgb: *rgb,
            hsv: rgb_to_hsv(*rgb),
            hex_text: format_hex(*rgb),
            notice: None,
            eyedropper: PendingDialog::new(),
            wheel_cache: None,
            vbar_cache: None,
        });

    if let Some(picked_opt) = st.eyedropper.poll() {
        if let Some(picked) = picked_opt {
            st.hsv = rgb_to_hsv(picked);
            st.hex_text = format_hex(picked);
            st.notice = None;
            *rgb = picked;
        } else {
            st.notice = Some("Screen color picker is unavailable in this session.".to_owned());
        }
    }

    let viewport = ctx.content_rect();
    let picker_picking = st.eyedropper.is_open();

    // Backdrop on Foreground (above base Settings, or below Tooltip Color Picker window) so Settings dims behind Color Picker.
    let bd_resp = egui::Area::new(Id::unique(("photon_color_picker_backdrop", id_salt)))
        .order(Order::Foreground)
        .fixed_pos(viewport.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(viewport.size());
            let (bg, _) = ui.allocate_exact_size(viewport.size(), Sense::click_and_drag());
            ui.painter()
                .rect_filled(bg, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 110));
        });
    ctx.move_to_top(bd_resp.response.layer_id);

    let pal = active_palette(ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::same(14))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let mut apply_clicked = false;
    let mut cancel_clicked = false;
    let mut win_open = *open;

    if !picker_picking && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        cancel_clicked = true;
    }

    let margin = 8.0_f32;
    let avail_outer_w = (viewport.width() - margin * 2.0).max(160.0);
    let inner_pad_x = frame.inner_margin.sum().x;
    let max_inner_w = (avail_outer_w - inner_pad_x).clamp(140.0, 344.0);
    let min_inner_w = 240.0_f32.min(max_inner_w);
    let init_pos = Pos2::new(
        (viewport.center().x - (max_inner_w + inner_pad_x) * 0.5).max(viewport.left() + margin),
        (viewport.center().y - 178.0).max(viewport.top() + margin),
    );
    let max_body_h = (viewport.height() - 96.0).max(80.0);
    Window::new("Custom Color")
        .id(Id::unique(("photon_color_picker_win", id_salt)))
        .order(Order::Tooltip)
        .open(&mut win_open)
        .collapsible(false)
        .resizable(false)
        .constrain_to(viewport.shrink(margin))
        .default_pos(init_pos)
        .min_width(min_inner_w)
        .max_width(max_inner_w)
        .max_height((viewport.height() - margin * 2.0).max(120.0))
        .auto_sized()
        .frame(frame)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("photon_color_picker_scroll", id_salt))
                .auto_shrink([true, true])
                .max_height(max_body_h)
                .show(ui, |ui| {
                    let wheel_side = 172.0_f32;
                    let bar_w = 22.0_f32;
                    let cur_rgb = hsv_to_rgb(st.hsv);

                    // 1. Color Wheel (H + S) + Brightness Bar (V) + Preview column
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;

                        // Cached HSV Color Wheel texture keyed on quantized V
                        let v_key = (st.hsv[2].clamp(0.0, 1.0) * 255.0).round() as u32;
                        let wheel_tex = match &st.wheel_cache {
                            Some((k, tex)) if *k == v_key => tex.clone(),
                            _ => {
                                let img = build_wheel_image(180, st.hsv[2]);
                                let tex = ui.ctx().load_texture(
                                    format!("photon_hsv_wheel_{id_salt}"),
                                    img,
                                    TextureOptions::LINEAR,
                                );
                                st.wheel_cache = Some((v_key, tex.clone()));
                                tex
                            }
                        };

                        let (w_rect, w_resp) = ui
                            .allocate_exact_size(Vec2::splat(wheel_side), Sense::click_and_drag());
                        ui.painter().image(
                            wheel_tex.id(),
                            w_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        let wheel_radius = wheel_side * 0.5 - 2.0;
                        ui.painter().circle_stroke(
                            w_rect.center(),
                            wheel_radius,
                            Stroke::new(1.0, pal.border_strong),
                        );
                        if (w_resp.clicked() || w_resp.dragged())
                            && let Some(pos) = w_resp.interact_pointer_pos()
                        {
                            let delta = pos - w_rect.center();
                            let dist = (delta.length() / wheel_radius).clamp(0.0, 1.0);
                            let mut angle = delta.y.atan2(delta.x) / std::f32::consts::TAU;
                            if angle < 0.0 {
                                angle += 1.0;
                            }
                            st.hsv[0] = angle;
                            st.hsv[1] = dist;
                            let nr = hsv_to_rgb(st.hsv);
                            st.hex_text = format_hex(nr);
                            *rgb = nr;
                        }
                        let marker_ang = st.hsv[0] * std::f32::consts::TAU;
                        let marker_pos = w_rect.center()
                            + Vec2::new(marker_ang.cos(), marker_ang.sin())
                                * (st.hsv[1] * wheel_radius);
                        ui.painter().circle_stroke(
                            marker_pos,
                            6.0,
                            Stroke::new(2.0, Color32::BLACK),
                        );
                        ui.painter().circle_stroke(
                            marker_pos,
                            4.5,
                            Stroke::new(1.8, Color32::WHITE),
                        );

                        // Brightness / Value vertical bar
                        let hs_key = (((st.hsv[0] * 360.0).round() as u32) << 8)
                            | ((st.hsv[1] * 255.0).round() as u32);
                        let vbar_tex = match &st.vbar_cache {
                            Some((k, tex)) if *k == hs_key => tex.clone(),
                            _ => {
                                let img = build_value_bar_image(16, 172, st.hsv[0], st.hsv[1]);
                                let tex = ui.ctx().load_texture(
                                    format!("photon_hsv_vbar_{id_salt}"),
                                    img,
                                    TextureOptions::LINEAR,
                                );
                                st.vbar_cache = Some((hs_key, tex.clone()));
                                tex
                            }
                        };
                        let (v_rect, v_resp) = ui.allocate_exact_size(
                            Vec2::new(bar_w, wheel_side),
                            Sense::click_and_drag(),
                        );
                        ui.painter().image(
                            vbar_tex.id(),
                            v_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        ui.painter().rect_stroke(
                            v_rect,
                            CornerRadius::same(3),
                            Stroke::new(1.0, pal.border_strong),
                            StrokeKind::Inside,
                        );
                        if (v_resp.clicked() || v_resp.dragged())
                            && let Some(pos) = v_resp.interact_pointer_pos()
                        {
                            let rel =
                                ((pos.y - v_rect.top()) / v_rect.height().max(1.0)).clamp(0.0, 1.0);
                            st.hsv[2] = 1.0 - rel;
                            let nr = hsv_to_rgb(st.hsv);
                            st.hex_text = format_hex(nr);
                            *rgb = nr;
                        }
                        let vy = v_rect.top() + (1.0 - st.hsv[2].clamp(0.0, 1.0)) * v_rect.height();
                        let ind = Rect::from_center_size(
                            Pos2::new(v_rect.center().x, vy),
                            Vec2::new(bar_w + 4.0, 6.0),
                        );
                        ui.painter().rect_stroke(
                            ind,
                            2.0,
                            Stroke::new(1.8, Color32::WHITE),
                            StrokeKind::Outside,
                        );
                        ui.painter().rect_stroke(
                            ind,
                            2.0,
                            Stroke::new(1.0, Color32::BLACK),
                            StrokeKind::Inside,
                        );

                        // Preview & RGB column
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            let (sw_r, _) =
                                ui.allocate_exact_size(Vec2::new(72.0, 44.0), Sense::hover());
                            let top_half = Rect::from_min_max(
                                sw_r.min,
                                Pos2::new(sw_r.right(), sw_r.center().y),
                            );
                            let bot_half = Rect::from_min_max(
                                Pos2::new(sw_r.left(), sw_r.center().y),
                                sw_r.max,
                            );
                            ui.painter().rect_filled(
                                top_half,
                                CornerRadius {
                                    nw: 4,
                                    ne: 4,
                                    sw: 0,
                                    se: 0,
                                },
                                Color32::from_rgb(cur_rgb[0], cur_rgb[1], cur_rgb[2]),
                            );
                            ui.painter().rect_filled(
                                bot_half,
                                CornerRadius {
                                    nw: 0,
                                    ne: 0,
                                    sw: 4,
                                    se: 4,
                                },
                                Color32::from_rgb(st.orig_rgb[0], st.orig_rgb[1], st.orig_rgb[2]),
                            );
                            ui.painter().rect_stroke(
                                sw_r,
                                CornerRadius::same(4),
                                Stroke::new(1.0, pal.border_strong),
                                StrokeKind::Inside,
                            );

                            let mut r_v = cur_rgb[0];
                            let mut g_v = cur_rgb[1];
                            let mut b_v = cur_rgb[2];
                            let mut rgb_changed = false;
                            for (lbl, val) in [("R", &mut r_v), ("G", &mut g_v), ("B", &mut b_v)] {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(lbl).color(pal.text_muted));
                                    if ui
                                        .add_sized(
                                            Vec2::new(50.0, 22.0),
                                            egui::DragValue::new(val).range(0..=255),
                                        )
                                        .changed()
                                    {
                                        rgb_changed = true;
                                    }
                                });
                            }
                            if rgb_changed {
                                let nr = [r_v, g_v, b_v];
                                st.hsv = rgb_to_hsv(nr);
                                st.hex_text = format_hex(nr);
                                *rgb = nr;
                            }

                            let pick_label = if picker_picking { "Picking…" } else { "Pick" };
                            if sized_button(
                                ui,
                                pick_label,
                                Some(Icon::ColorTune),
                                ButtonVariant::Secondary,
                                !picker_picking,
                                DesignTokens::CONTROL_HEIGHT,
                                8.0,
                            )
                            .on_hover_text("Pick color from screen (XDG Portal)")
                            .clicked()
                            {
                                st.notice = None;
                                st.eyedropper.pick_screen_color(ui.ctx());
                            }
                        });
                    });

                    ui.add_space(10.0);

                    // 2. Hex Code row + Quick Studio Swatches
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(egui::RichText::new("Hex").color(pal.text_secondary));
                        let hex_edit = ui.add(
                            TextEdit::singleline(&mut st.hex_text)
                                .desired_width(82.0)
                                .hint_text("#RRGGBB"),
                        );
                        if hex_edit.changed()
                            && let Some(parsed) = parse_hex(&st.hex_text)
                        {
                            st.hsv = rgb_to_hsv(parsed);
                            *rgb = parsed;
                        }
                        ui.add_space(4.0);
                        for preset in [
                            [0, 0, 0],
                            [18, 20, 24],
                            [24, 24, 28],
                            [96, 96, 102],
                            [212, 214, 220],
                            [255, 255, 255],
                        ] {
                            let (sr, sresp) =
                                ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                            ui.painter().rect_filled(
                                sr,
                                CornerRadius::same(3),
                                Color32::from_rgb(preset[0], preset[1], preset[2]),
                            );
                            let border_col = if cur_rgb == preset {
                                pal.accent
                            } else {
                                pal.border_strong
                            };
                            ui.painter().rect_stroke(
                                sr,
                                CornerRadius::same(3),
                                Stroke::new(if cur_rgb == preset { 2.0 } else { 1.0 }, border_col),
                                StrokeKind::Inside,
                            );
                            if sresp.on_hover_text(format_hex(preset)).clicked() {
                                st.hsv = rgb_to_hsv(preset);
                                st.hex_text = format_hex(preset);
                                *rgb = preset;
                            }
                        }
                    });

                    if let Some(msg) = &st.notice {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(msg)
                                .size(DesignTokens::TEXT_CAPTION)
                                .color(pal.text_muted),
                        );
                    }
                });

            let inner_w = ui.available_width().max(140.0);
            let foot = dialog_footer(ui, inner_w, &DialogFooterSpec::ok_cancel("OK", "Cancel"));
            match foot.clicked {
                Some(DialogAction::Ok) => apply_clicked = true,
                Some(DialogAction::Cancel) => cancel_clicked = true,
                _ => {}
            }
        });

    if !win_open {
        cancel_clicked = true;
    }

    if apply_clicked {
        *rgb = hsv_to_rgb(st.hsv);
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<ColorPickerState>(state_id);
        });
        return ColorPickerOutcome {
            open: false,
            applied: true,
            rgb: *rgb,
        };
    }

    if cancel_clicked {
        *rgb = st.orig_rgb;
        *open = false;
        ctx.data_mut(|d| {
            d.remove::<ColorPickerState>(state_id);
        });
        return ColorPickerOutcome {
            open: false,
            applied: false,
            rgb: st.orig_rgb,
        };
    }

    ctx.data_mut(|d| d.insert_temp(state_id, st));
    ColorPickerOutcome {
        open: true,
        applied: false,
        rgb: hsv_to_rgb(
            ctx.data(|d| d.get_temp::<ColorPickerState>(state_id))
                .map_or_else(|| rgb_to_hsv(*rgb), |s| s.hsv),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_and_hsv_conversion_preserve_color() {
        let rgb = [0x3B, 0x82, 0xF6];
        let hex = format_hex(rgb);
        assert_eq!(hex, "#3B82F6");
        assert_eq!(parse_hex(&hex), Some(rgb));
        assert_eq!(parse_hex("3b82f6"), Some(rgb));
        assert_eq!(hsv_to_rgb(rgb_to_hsv(rgb)), rgb);
    }

    #[test]
    fn color_picker_dialog_renders_hsv_wheel_value_bar_and_keeps_open() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut open = true;
        let mut rgb = [0x22, 0x44, 0x88];
        let mut outcome = ColorPickerOutcome {
            open: true,
            applied: false,
            rgb,
        };
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 560.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |_ui| {
            outcome = color_picker_dialog(&ctx, "test_picker", &mut open, &mut rgb);
        });
        out.textures_delta.clear();
        assert!(outcome.open);
        assert!(!outcome.applied);
        assert_eq!(outcome.rgb, [0x22, 0x44, 0x88]);
    }
}
