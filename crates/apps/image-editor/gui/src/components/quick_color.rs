//! Live non-blocking Quick Color Popover (Photoshop/Krita-inspired):
//! compact HSV square + Hue bar, `#RRGGBB` input, 1-shot Canvas Eyedropper,
//! Recent Colors, and Quick Swatches anchored beside the clicked swatch/button.

use comp_egui_kit::theme::{DesignTokens, active_palette};
use comp_egui_kit::{Icon, SegmentOption, paint_icon, segmented_control};
use editor_protocol::{EditorCommand, EditorState};
use egui::ecolor::Hsva;
use egui::{
    Color32, ColorImage, Context, CornerRadius, Frame, Id, Key, Margin, Order, Pos2, Rect, Sense,
    Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Vec2,
};

use super::{ColorPickerTarget, EditorUiIntent};

const POPOVER_W: f32 = 244.0;
const SV_H: f32 = 112.0;
const HUE_H: f32 = 14.0;
const MAX_RECENT_COLORS: usize = 10;

const QUICK_SWATCHES: [[u8; 3]; 12] = [
    [255, 255, 255],
    [192, 192, 192],
    [128, 128, 128],
    [64, 64, 64],
    [0, 0, 0],
    [239, 68, 68],
    [249, 115, 22],
    [234, 179, 8],
    [34, 197, 94],
    [6, 182, 212],
    [59, 130, 246],
    [168, 85, 247],
];

pub struct QuickColorPopoverState {
    pub open: bool,
    pub opened_this_frame: bool,
    pub anchor: Pos2,
    pub target: ColorPickerTarget,
    pub hsv: [f32; 3],
    pub hex_input: String,
    pub recent_colors: Vec<[u8; 3]>,
    pub picking_from_canvas: bool,
    sv_tex: Option<(u16, TextureHandle)>,
    hue_tex: Option<TextureHandle>,
}

impl Default for QuickColorPopoverState {
    fn default() -> Self {
        Self {
            open: false,
            opened_this_frame: false,
            anchor: Pos2::new(64.0, 200.0),
            target: ColorPickerTarget::Foreground,
            hsv: [0.0, 0.0, 1.0],
            hex_input: "#FFFFFF".to_owned(),
            recent_colors: vec![
                [255, 255, 255],
                [0, 0, 0],
                [239, 68, 68],
                [59, 130, 246],
                [34, 197, 94],
                [234, 179, 8],
            ],
            picking_from_canvas: false,
            sv_tex: None,
            hue_tex: None,
        }
    }
}

impl QuickColorPopoverState {
    pub fn toggle(&mut self, target: Option<ColorPickerTarget>, anchor: Pos2, state: &EditorState) {
        let next_target = target.unwrap_or(self.target);
        if self.open && (target.is_none() || self.target == next_target) {
            self.open = false;
            return;
        }
        self.target = next_target;
        self.anchor = anchor;
        self.open = true;
        self.opened_this_frame = true;
        self.picking_from_canvas = false;
        self.sync_from_state(state);
    }

    pub fn sync_from_state(&mut self, state: &EditorState) {
        let rgba = match self.target {
            ColorPickerTarget::Background => state.bg_color,
            _ => state.fg_color,
        };
        let rgb = [rgba[0], rgba[1], rgba[2]];
        let hsva = Hsva::from_srgb(rgb);
        self.hsv = [hsva.h, hsva.s, hsva.v];
        self.hex_input = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
    }

    pub fn push_recent(&mut self, rgb: [u8; 3]) {
        self.recent_colors.retain(|&c| c != rgb);
        self.recent_colors.insert(0, rgb);
        self.recent_colors.truncate(MAX_RECENT_COLORS);
    }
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

fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

fn ensure_hue_texture<'a>(ctx: &Context, slot: &'a mut Option<TextureHandle>) -> &'a TextureHandle {
    slot.get_or_insert_with(|| {
        let w = 180usize;
        let mut pixels = Vec::with_capacity(w);
        for x in 0..w {
            let h = x as f32 / (w - 1) as f32;
            let [r, g, b] = Hsva::new(h, 1.0, 1.0, 1.0).to_srgb();
            pixels.push(Color32::from_rgb(r, g, b));
        }
        ctx.load_texture(
            "quick_color_hue_bar",
            ColorImage::new([w, 1], pixels),
            TextureOptions::LINEAR,
        )
    })
}

fn ensure_sv_texture<'a>(
    ctx: &Context,
    hue: f32,
    slot: &'a mut Option<(u16, TextureHandle)>,
) -> &'a TextureHandle {
    let key = (hue.rem_euclid(1.0) * 360.0).round() as u16 % 360;
    let needs_rebuild = slot.as_ref().is_none_or(|(k, _)| *k != key);
    if needs_rebuild {
        let sz = 64usize;
        let h = key as f32 / 360.0;
        let mut pixels = Vec::with_capacity(sz * sz);
        for y in 0..sz {
            let v = 1.0 - (y as f32 / (sz - 1) as f32);
            for x in 0..sz {
                let s = x as f32 / (sz - 1) as f32;
                let [r, g, b] = Hsva::new(h, s, v, 1.0).to_srgb();
                pixels.push(Color32::from_rgb(r, g, b));
            }
        }
        let tex = ctx.load_texture(
            format!("quick_color_sv_{key}"),
            ColorImage::new([sz, sz], pixels),
            TextureOptions::LINEAR,
        );
        *slot = Some((key, tex));
    }
    &slot.as_ref().expect("sv texture initialized").1
}

fn emit_color(target: ColorPickerTarget, rgb: [u8; 3], intents: &mut Vec<EditorUiIntent>) {
    let rgba = [rgb[0], rgb[1], rgb[2], 255];
    match target {
        ColorPickerTarget::Background => {
            intents.push(EditorUiIntent::Command(EditorCommand::SetBackgroundColor {
                rgba,
            }));
        }
        _ => {
            intents.push(EditorUiIntent::Command(EditorCommand::SetForegroundColor {
                rgba,
            }));
        }
    }
}

pub fn render_quick_color_popover(
    ctx: &Context,
    state: &EditorState,
    qc: &mut QuickColorPopoverState,
) -> Vec<EditorUiIntent> {
    let mut intents = Vec::new();
    if !qc.open {
        return intents;
    }

    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        qc.open = false;
        return intents;
    }

    let pal = active_palette(ctx);
    let screen = ctx.content_rect();
    let est_h = 280.0;
    let pos = Pos2::new(
        qc.anchor.x.clamp(
            screen.left() + 8.0,
            (screen.right() - POPOVER_W - 8.0).max(8.0),
        ),
        qc.anchor
            .y
            .clamp(screen.top() + 8.0, (screen.bottom() - est_h - 8.0).max(8.0)),
    );

    let area_resp = egui::Area::new(Id::NULL.with("editor_quick_color_popover"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            Frame::new()
                .fill(pal.bg_elevated)
                .stroke(Stroke::new(1.0, pal.border_strong))
                .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(POPOVER_W - 20.0);
                    let inner_w = ui.available_width();

                    // 1. Target segmented control (FG / BG) + Swap & Reset
                    ui.horizontal(|ui| {
                        let seg_idx = usize::from(qc.target == ColorPickerTarget::Background);
                        let seg_out = segmented_control(
                            ui,
                            &[
                                SegmentOption {
                                    id: "qc-fg",
                                    label: "FG",
                                    icon: None,
                                    tooltip: "Foreground Color",
                                },
                                SegmentOption {
                                    id: "qc-bg",
                                    label: "BG",
                                    icon: None,
                                    tooltip: "Background Color",
                                },
                            ],
                            seg_idx,
                            100.0,
                        );
                        if let Some(new_idx) = seg_out.clicked_index {
                            qc.target = if new_idx == 0 {
                                ColorPickerTarget::Foreground
                            } else {
                                ColorPickerTarget::Background
                            };
                            qc.sync_from_state(state);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (more_r, more_resp) =
                                ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                            paint_icon(
                                ui.painter(),
                                more_r.shrink(3.0),
                                Icon::Sliders,
                                if more_resp.hovered() {
                                    pal.text_primary
                                } else {
                                    pal.text_muted
                                },
                            );
                            if more_resp.on_hover_text("Full Color Picker…").clicked() {
                                qc.open = false;
                                intents.push(EditorUiIntent::OpenColorPicker(qc.target));
                            }

                            let (swap_r, swap_resp) =
                                ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                            paint_icon(
                                ui.painter(),
                                swap_r.shrink(3.0),
                                Icon::SwapColors,
                                if swap_resp.hovered() {
                                    pal.text_primary
                                } else {
                                    pal.text_muted
                                },
                            );
                            if swap_resp.on_hover_text("Swap FG/BG (X)").clicked() {
                                intents.push(EditorUiIntent::Command(EditorCommand::SwapColors));
                                qc.sync_from_state(state);
                            }
                        });
                    });

                    ui.add_space(8.0);

                    // 2. Live SV Square
                    let (sv_rect, sv_resp) =
                        ui.allocate_exact_size(Vec2::new(inner_w, SV_H), Sense::click_and_drag());
                    let sv_tex = ensure_sv_texture(ctx, qc.hsv[0], &mut qc.sv_tex);
                    ui.painter().image(
                        sv_tex.id(),
                        sv_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(
                        sv_rect,
                        CornerRadius::same(3),
                        Stroke::new(1.0, pal.border_strong),
                        StrokeKind::Inside,
                    );
                    if (sv_resp.clicked() || sv_resp.dragged())
                        && let Some(p) = sv_resp.interact_pointer_pos()
                    {
                        qc.hsv[1] = ((p.x - sv_rect.left()) / sv_rect.width()).clamp(0.0, 1.0);
                        qc.hsv[2] =
                            (1.0 - (p.y - sv_rect.top()) / sv_rect.height()).clamp(0.0, 1.0);
                        let rgb = hsv_to_rgb(qc.hsv);
                        qc.hex_input = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                        emit_color(qc.target, rgb, &mut intents);
                    }
                    if sv_resp.drag_stopped() || sv_resp.clicked() {
                        qc.push_recent(hsv_to_rgb(qc.hsv));
                    }
                    let cursor_pt = Pos2::new(
                        sv_rect.left() + qc.hsv[1] * sv_rect.width(),
                        sv_rect.top() + (1.0 - qc.hsv[2]) * sv_rect.height(),
                    );
                    ui.painter()
                        .circle_stroke(cursor_pt, 5.5, Stroke::new(1.5, Color32::BLACK));
                    ui.painter()
                        .circle_stroke(cursor_pt, 4.5, Stroke::new(1.5, Color32::WHITE));

                    ui.add_space(6.0);

                    // 3. Hue bar
                    let (hue_rect, hue_resp) =
                        ui.allocate_exact_size(Vec2::new(inner_w, HUE_H), Sense::click_and_drag());
                    let hue_tex = ensure_hue_texture(ctx, &mut qc.hue_tex);
                    ui.painter().image(
                        hue_tex.id(),
                        hue_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(
                        hue_rect,
                        CornerRadius::same(3),
                        Stroke::new(1.0, pal.border_strong),
                        StrokeKind::Inside,
                    );
                    if (hue_resp.clicked() || hue_resp.dragged())
                        && let Some(p) = hue_resp.interact_pointer_pos()
                    {
                        qc.hsv[0] = ((p.x - hue_rect.left()) / hue_rect.width()).clamp(0.0, 0.9999);
                        let rgb = hsv_to_rgb(qc.hsv);
                        qc.hex_input = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                        emit_color(qc.target, rgb, &mut intents);
                    }
                    if hue_resp.drag_stopped() || hue_resp.clicked() {
                        qc.push_recent(hsv_to_rgb(qc.hsv));
                    }
                    let hx = hue_rect.left() + qc.hsv[0].rem_euclid(1.0) * hue_rect.width();
                    let thumb = Rect::from_center_size(
                        Pos2::new(hx, hue_rect.center().y),
                        Vec2::new(6.0, HUE_H + 2.0),
                    );
                    ui.painter().rect_stroke(
                        thumb,
                        CornerRadius::same(2),
                        Stroke::new(1.5, Color32::WHITE),
                        StrokeKind::Outside,
                    );

                    ui.add_space(8.0);

                    // 4. Current preview swatch + Hex input + Canvas Eyedropper button
                    let cur_rgb = hsv_to_rgb(qc.hsv);
                    ui.horizontal(|ui| {
                        let (prev_r, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                        ui.painter().rect(
                            prev_r,
                            CornerRadius::same(3),
                            Color32::from_rgb(cur_rgb[0], cur_rgb[1], cur_rgb[2]),
                            Stroke::new(1.0, pal.border_strong),
                            StrokeKind::Inside,
                        );
                        let hex_w = (inner_w - 24.0 - 26.0 - 12.0).max(80.0);
                        let hex_resp = ui.add_sized(
                            Vec2::new(hex_w, 24.0),
                            TextEdit::singleline(&mut qc.hex_input).hint_text("#RRGGBB"),
                        );
                        if hex_resp.changed()
                            && let Some(parsed) = parse_hex_rgb(&qc.hex_input)
                        {
                            let hsva = Hsva::from_srgb(parsed);
                            qc.hsv = [hsva.h, hsva.s, hsva.v];
                            qc.push_recent(parsed);
                            emit_color(qc.target, parsed, &mut intents);
                        }
                        let (eye_r, eye_resp) =
                            ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                        ui.painter().rect(
                            eye_r,
                            CornerRadius::same(3),
                            if eye_resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_surface
                            },
                            Stroke::new(1.0, pal.border),
                            StrokeKind::Inside,
                        );
                        paint_icon(
                            ui.painter(),
                            eye_r.shrink(4.0),
                            Icon::Eyedropper,
                            pal.text_primary,
                        );
                        if eye_resp.on_hover_text("Pick color from canvas").clicked() {
                            qc.open = false;
                            qc.picking_from_canvas = true;
                        }
                    });

                    ui.add_space(8.0);

                    // 5. Recent Colors
                    if !qc.recent_colors.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                            for &rgb in &qc.recent_colors.clone() {
                                let (r, resp) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                                ui.painter().rect(
                                    r,
                                    CornerRadius::same(2),
                                    Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                    Stroke::new(
                                        1.0,
                                        if resp.hovered() {
                                            pal.text_primary
                                        } else {
                                            pal.border
                                        },
                                    ),
                                    StrokeKind::Inside,
                                );
                                if resp.clicked() {
                                    let hsva = Hsva::from_srgb(rgb);
                                    qc.hsv = [hsva.h, hsva.s, hsva.v];
                                    qc.hex_input =
                                        format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                                    emit_color(qc.target, rgb, &mut intents);
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }

                    // 6. Quick Swatches
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                        for rgb in QUICK_SWATCHES {
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                            ui.painter().rect(
                                r,
                                CornerRadius::same(2),
                                Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                Stroke::new(
                                    1.0,
                                    if resp.hovered() {
                                        pal.text_primary
                                    } else {
                                        pal.border
                                    },
                                ),
                                StrokeKind::Inside,
                            );
                            if resp.clicked() {
                                let hsva = Hsva::from_srgb(rgb);
                                qc.hsv = [hsva.h, hsva.s, hsva.v];
                                qc.hex_input =
                                    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                                qc.push_recent(rgb);
                                emit_color(qc.target, rgb, &mut intents);
                            }
                        }
                    });
                });
        });

    // Close when clicking outside (skip on the opening frame)
    if qc.opened_this_frame {
        qc.opened_this_frame = false;
    } else if ctx.input(|i| i.pointer.any_pressed())
        && ctx
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| !area_resp.response.rect.contains(p))
    {
        qc.open = false;
    }

    intents
}
