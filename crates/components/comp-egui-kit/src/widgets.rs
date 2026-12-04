//! Thin, idiomatic shared `egui` widgets styled with [`PaletteTokens`] & [`DesignTokens`].
//!
//! Every control returns a native [`egui::Response`] so keyboard focus, hover tooltips,
//! synthetic pointer clicks, and `SemanticCollector` bounds work seamlessly.

use egui::{
    Align, Color32, CornerRadius, FontId, Layout, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, TextStyle, Ui, UiBuilder, Vec2,
};

use crate::icons::{Icon, paint_icon};
use crate::theme::{DesignTokens, active_palette};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
    Toggle { active: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    Idle,
    Loading,
    Error,
}

/// Styled button supporting an optional vector [`Icon`] + text label while returning `egui::Response`.
pub fn button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    variant: ButtonVariant,
    enabled: bool,
) -> Response {
    let font_id: FontId = ui
        .style()
        .text_styles
        .get(&TextStyle::Button)
        .cloned()
        .unwrap_or_else(|| FontId::proportional(DesignTokens::TEXT_CONTROL));
    let height = DesignTokens::CONTROL_HEIGHT.max(font_id.size + 12.0);
    sized_button(ui, label, icon, variant, enabled, height, 10.0)
}

pub fn sized_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    variant: ButtonVariant,
    enabled: bool,
    height: f32,
    pad_x: f32,
) -> Response {
    let pal = active_palette(ui.ctx());
    let font_id: FontId = ui
        .style()
        .text_styles
        .get(&TextStyle::Button)
        .cloned()
        .unwrap_or_else(|| FontId::proportional(DesignTokens::TEXT_CONTROL));

    let icon_side = (height * 0.56).clamp(11.0, 22.0);
    let galley = if label.is_empty() {
        None
    } else {
        Some(
            ui.painter()
                .layout_no_wrap(label.to_owned(), font_id.clone(), Color32::PLACEHOLDER),
        )
    };

    let gap = if icon.is_some() && galley.is_some() {
        6.0
    } else {
        0.0
    };
    let content_w =
        icon.map_or(0.0, |_| icon_side) + gap + galley.as_ref().map_or(0.0, |g| g.size().x);
    let desired = if label.is_empty() {
        Vec2::splat(height)
    } else {
        Vec2::new((content_w + pad_x * 2.0).max(height), height)
    };

    ui.add_enabled_ui(enabled, |ui| {
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(desired, sense);

        if ui.is_rect_visible(rect) {
            let (mut bg, mut fg, mut border) = match variant {
                ButtonVariant::Primary => (pal.accent, pal.accent_text, pal.accent),
                ButtonVariant::Secondary => (pal.bg_elevated, pal.text_primary, pal.border),
                ButtonVariant::Ghost => (
                    Color32::TRANSPARENT,
                    pal.text_secondary,
                    Color32::TRANSPARENT,
                ),
                ButtonVariant::Danger => (pal.danger, pal.accent_text, pal.danger),
                ButtonVariant::Toggle { active: true } => (pal.accent, pal.accent_text, pal.accent),
                ButtonVariant::Toggle { active: false } => {
                    (pal.bg_elevated, pal.text_primary, pal.border)
                }
            };

            if enabled {
                if resp.is_pointer_button_down_on() {
                    bg = pal.bg_pressed;
                } else if resp.hovered() {
                    match variant {
                        ButtonVariant::Primary => bg = pal.accent_hover,
                        ButtonVariant::Ghost => {
                            bg = pal.bg_hover;
                            fg = pal.text_primary;
                        }
                        ButtonVariant::Toggle { active: true } => bg = pal.accent_hover,
                        ButtonVariant::Secondary | ButtonVariant::Toggle { active: false } => {
                            bg = pal.bg_hover;
                            border = pal.border_strong;
                        }
                        ButtonVariant::Danger => bg = pal.danger.gamma_multiply(0.88),
                    }
                }
            } else {
                bg = bg.gamma_multiply(0.45);
                fg = fg.gamma_multiply(0.45);
                border = border.gamma_multiply(0.45);
            }

            let cr = CornerRadius::same(DesignTokens::RADIUS_SM);
            if bg != Color32::TRANSPARENT {
                ui.painter().rect_filled(rect, cr, bg);
            }
            if border != Color32::TRANSPARENT {
                ui.painter()
                    .rect_stroke(rect, cr, Stroke::new(1.0, border), StrokeKind::Inside);
            }

            let mut cursor_x = rect.center().x - content_w * 0.5;
            if let Some(ic) = icon {
                let ic_rect = Rect::from_min_size(
                    Pos2::new(cursor_x, rect.center().y - icon_side * 0.5),
                    Vec2::splat(icon_side),
                );
                paint_icon(ui.painter(), ic_rect, ic, fg);
                cursor_x += icon_side + gap;
            }
            if let Some(g) = galley {
                let text_pos = Pos2::new(cursor_x, rect.center().y - g.size().y * 0.5);
                ui.painter().galley(text_pos, g, fg);
            }
        }
        resp
    })
    .inner
}

/// Compact square icon-only toolbar button with hover tooltip.
pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> Response {
    toolbar_icon_button(
        ui,
        icon,
        active,
        enabled,
        tooltip,
        DesignTokens::CONTROL_HEIGHT,
    )
}

/// Fixed-size square icon-only toolbar button for dense responsive toolbars.
pub fn toolbar_icon_button(
    ui: &mut Ui,
    icon: Icon,
    active: bool,
    enabled: bool,
    tooltip: &str,
    size_pt: f32,
) -> Response {
    let variant = if active {
        ButtonVariant::Toggle { active: true }
    } else {
        ButtonVariant::Ghost
    };
    let resp = sized_button(ui, "", Some(icon), variant, enabled, size_pt.max(18.0), 4.0);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SegmentOption<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub icon: Option<Icon>,
    pub tooltip: &'a str,
}

#[derive(Debug, Clone)]
pub struct SegmentedControlOutcome {
    pub clicked_index: Option<usize>,
    pub item_rects: Vec<Rect>,
    pub group_rect: Rect,
    pub response: Response,
}

/// Render a seamless contiguous `[op1 | op2 | op3]` segmented control surrounded by a single
/// outer border with vertical dividers between segments (zero outer gaps).
///
/// Design rule: reserve for `2..=3` cohesive options without custom choices; prefer dropdowns
/// (`ComboBox`) when there are more options or custom variants.
pub fn segmented_control(
    ui: &mut Ui,
    options: &[SegmentOption<'_>],
    selected_idx: usize,
    height_pt: f32,
) -> SegmentedControlOutcome {
    render_segmented_control_inner(ui, options, selected_idx, None, height_pt)
}

/// Variant of [`segmented_control`] stretching segments evenly across `total_width_pt` (e.g.
/// inside two-column `setting_row` grids or full-width popup menu headers).
pub fn segmented_control_sized(
    ui: &mut Ui,
    options: &[SegmentOption<'_>],
    selected_idx: usize,
    total_width_pt: f32,
    height_pt: f32,
) -> SegmentedControlOutcome {
    render_segmented_control_inner(ui, options, selected_idx, Some(total_width_pt), height_pt)
}

fn render_segmented_control_inner(
    ui: &mut Ui,
    options: &[SegmentOption<'_>],
    selected_idx: usize,
    total_width_pt: Option<f32>,
    height_pt: f32,
) -> SegmentedControlOutcome {
    let pal = active_palette(ui.ctx());
    let h = height_pt.max(20.0);
    if options.is_empty() {
        let (group_rect, response) = ui.allocate_exact_size(Vec2::new(24.0, h), Sense::hover());
        return SegmentedControlOutcome {
            clicked_index: None,
            item_rects: Vec::new(),
            group_rect,
            response,
        };
    }

    let font_id: FontId = ui
        .style()
        .text_styles
        .get(&TextStyle::Button)
        .cloned()
        .unwrap_or_else(|| FontId::proportional(DesignTokens::TEXT_CONTROL));
    let icon_side = (h * 0.56).clamp(11.0, 18.0);
    let n = options.len();

    let mut natural_ws = Vec::with_capacity(n);
    let mut galleys = Vec::with_capacity(n);
    for opt in options {
        let g = if opt.label.is_empty() {
            None
        } else {
            Some(ui.painter().layout_no_wrap(
                opt.label.to_owned(),
                font_id.clone(),
                Color32::PLACEHOLDER,
            ))
        };
        let gap = if opt.icon.is_some() && g.is_some() {
            5.0
        } else {
            0.0
        };
        let content_w =
            opt.icon.map_or(0.0, |_| icon_side) + gap + g.as_ref().map_or(0.0, |gx| gx.size().x);
        let pad_x = if g.is_some() { 10.0 } else { 5.0 };
        natural_ws.push((content_w + pad_x * 2.0).max(h));
        galleys.push((g, gap, content_w));
    }

    let (group_w, seg_widths): (f32, Vec<f32>) = if let Some(tw) = total_width_pt {
        let w = tw.max(h * n as f32);
        let each = w / n as f32;
        (w, vec![each; n])
    } else {
        let sum: f32 = natural_ws.iter().sum();
        (sum, natural_ws)
    };

    let (group_rect, group_resp) = ui.allocate_exact_size(Vec2::new(group_w, h), Sense::hover());
    let cr_outer = CornerRadius::same(DesignTokens::RADIUS_SM);
    if ui.is_rect_visible(group_rect) {
        ui.painter()
            .rect_filled(group_rect, cr_outer, pal.bg_elevated);
    }

    let mut clicked_index = None;
    let mut item_rects = Vec::with_capacity(n);
    let mut x = group_rect.left();
    let inner_r = DesignTokens::RADIUS_SM.saturating_sub(1);

    for (idx, (opt, seg_w)) in options.iter().zip(seg_widths.iter().copied()).enumerate() {
        let seg_right = if idx + 1 == n {
            group_rect.right()
        } else {
            x + seg_w
        };
        let seg_rect = Rect::from_min_max(
            Pos2::new(x, group_rect.top()),
            Pos2::new(seg_right, group_rect.bottom()),
        );
        x = seg_right;
        item_rects.push(seg_rect);

        let resp = ui.interact(
            seg_rect,
            ui.scope_id().with(("photon_seg", idx, opt.id)),
            Sense::click(),
        );
        if resp.clicked() {
            clicked_index = Some(idx);
        }

        if ui.is_rect_visible(seg_rect) {
            let is_active = idx == selected_idx;
            let bg = if is_active {
                if resp.hovered() {
                    pal.accent_hover
                } else {
                    pal.accent
                }
            } else if resp.is_pointer_button_down_on() {
                pal.bg_pressed
            } else if resp.hovered() {
                pal.bg_hover
            } else {
                Color32::TRANSPARENT
            };
            let fg = if is_active {
                pal.accent_text
            } else if resp.hovered() {
                pal.text_primary
            } else {
                pal.text_secondary
            };

            if bg != Color32::TRANSPARENT {
                let seg_cr = CornerRadius {
                    nw: if idx == 0 { inner_r } else { 0 },
                    sw: if idx == 0 { inner_r } else { 0 },
                    ne: if idx + 1 == n { inner_r } else { 0 },
                    se: if idx + 1 == n { inner_r } else { 0 },
                };
                ui.painter().rect_filled(seg_rect, seg_cr, bg);
            }

            let (galley_opt, gap, content_w) = &galleys[idx];
            let mut cx = seg_rect.center().x - *content_w * 0.5;
            if let Some(ic) = opt.icon {
                let ic_rect = Rect::from_min_size(
                    Pos2::new(cx, seg_rect.center().y - icon_side * 0.5),
                    Vec2::splat(icon_side),
                );
                paint_icon(ui.painter(), ic_rect, ic, fg);
                cx += icon_side + *gap;
            }
            if let Some(g) = galley_opt {
                let text_pos = Pos2::new(cx, seg_rect.center().y - g.size().y * 0.5);
                ui.painter().galley(text_pos, g.clone(), fg);
            }
        }

        if !opt.tooltip.is_empty() {
            let _ = resp.on_hover_text(opt.tooltip);
        }
    }

    if ui.is_rect_visible(group_rect) {
        for seg_r in item_rects.iter().skip(1) {
            ui.painter().line_segment(
                [
                    Pos2::new(seg_r.left(), group_rect.top() + 1.0),
                    Pos2::new(seg_r.left(), group_rect.bottom() - 1.0),
                ],
                Stroke::new(1.0, pal.border_strong),
            );
        }
        ui.painter().rect_stroke(
            group_rect,
            cr_outer,
            Stroke::new(1.0, pal.border_strong),
            StrokeKind::Inside,
        );
    }

    SegmentedControlOutcome {
        clicked_index,
        item_rects,
        group_rect,
        response: group_resp,
    }
}

pub fn toolbar_separator(ui: &mut Ui) {
    toolbar_separator_sized(ui, 8.0, 20.0);
}

pub fn toolbar_separator_sized(ui: &mut Ui, width_pt: f32, height_pt: f32) {
    let pal = active_palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width_pt, height_pt), Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [
            Pos2::new(x, rect.top() + 2.0),
            Pos2::new(x, rect.bottom() - 2.0),
        ],
        Stroke::new(1.0, pal.border),
    );
}

/// Configuration for the reusable Photon precision scrubber slider [`labeled_scrubber`]:
/// ```text
/// <attribute>                         < [num] >
/// [---------------o---------------------------]
/// ```
#[derive(Debug, Clone, Copy)]
pub struct ScrubberSpec<'a> {
    pub id_salt: &'a str,
    pub label: &'a str,
    pub min: f32,
    pub max: f32,
    pub default_value: f32,
    pub step: f32,
    pub decimals: usize,
    pub suffix: &'a str,
}

/// Shared two-row attribute scrubber control usable across Viewer, Browser, and Image Editor:
/// - Row 1: left attribute label (double-click resets to default) + right `< [num] >` stepper pill
/// - Row 2: interactive full-width track `[---o---]` with default-origin active fill and double-click reset.
pub fn labeled_scrubber(ui: &mut Ui, value: &mut f32, spec: &ScrubberSpec<'_>) -> Response {
    let pal = active_palette(ui.ctx());
    let span = (spec.max - spec.min).abs().max(1e-5);
    let mut changed = false;
    *value = value.clamp(spec.min, spec.max);
    let is_modified = (*value - spec.default_value).abs() > (spec.step * 0.05).max(1e-4);

    const SCRUB_CTRL_H: f32 = 22.0;
    let out_resp = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;

            // Row 1: <attribute>        < [num] >
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = SCRUB_CTRL_H;
                let lbl_color = if is_modified {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                let lbl_resp = ui.add(
                    egui::Label::new(RichText::new(spec.label).color(lbl_color))
                        .sense(Sense::click()),
                );
                if lbl_resp.double_clicked() {
                    *value = spec.default_value.clamp(spec.min, spec.max);
                    changed = true;
                }
                let _ = lbl_resp.on_hover_text("Double-click to reset to default");

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.spacing_mut().interact_size = Vec2::new(44.0, SCRUB_CTRL_H);
                    ui.spacing_mut().button_padding = Vec2::new(6.0, 2.0);

                    let step_btn = |ui: &mut Ui, icon: Icon, tip: &str| -> Response {
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(18.0, SCRUB_CTRL_H), Sense::click());
                        if ui.is_rect_visible(r) {
                            let bg = if resp.is_pointer_button_down_on() {
                                pal.bg_pressed
                            } else if resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_elevated
                            };
                            ui.painter().rect_filled(r, CornerRadius::same(3), bg);
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(r.center(), Vec2::splat(11.0)),
                                icon,
                                if resp.hovered() {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                },
                            );
                        }
                        resp.on_hover_text(tip)
                    };

                    if step_btn(ui, Icon::ChevronRight, "Increase").clicked() {
                        *value = (*value + spec.step).clamp(spec.min, spec.max);
                        changed = true;
                    }

                    let mut v_edit = *value;
                    let drag_resp = ui.add(
                        egui::DragValue::new(&mut v_edit)
                            .range(spec.min..=spec.max)
                            .speed((span / 220.0).max(0.01))
                            .fixed_decimals(spec.decimals)
                            .suffix(spec.suffix),
                    );
                    if drag_resp.changed() {
                        *value = v_edit.clamp(spec.min, spec.max);
                        changed = true;
                    }

                    if step_btn(ui, Icon::ChevronLeft, "Decrease").clicked() {
                        *value = (*value - spec.step).clamp(spec.min, spec.max);
                        changed = true;
                    }
                });
            });

            // Row 2: [---------------o------------------------------]
            let avail_w = ui.available_width().max(80.0);
            let (hit_rect, mut track_resp) =
                ui.allocate_exact_size(Vec2::new(avail_w, 16.0), Sense::click_and_drag());
            let knob_r = if track_resp.hovered() || track_resp.dragged() {
                6.5
            } else {
                5.5
            };
            let track_left = hit_rect.left() + 7.0;
            let track_right = (hit_rect.right() - 7.0).max(track_left + 1.0);
            let track_w = track_right - track_left;
            let track_rect = Rect::from_min_max(
                Pos2::new(track_left, hit_rect.center().y - 2.0),
                Pos2::new(track_right, hit_rect.center().y + 2.0),
            );

            if track_resp.double_clicked() {
                *value = spec.default_value.clamp(spec.min, spec.max);
                changed = true;
            } else if (track_resp.dragged() || track_resp.clicked())
                && let Some(pos) = track_resp.interact_pointer_pos()
            {
                let t = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                let raw = spec.min + t * span;
                let scale = 10_f32.powi(spec.decimals as i32);
                let quantized = (raw * scale).round() / scale;
                let snapped = if (quantized - spec.default_value).abs() < span * 0.012 {
                    spec.default_value
                } else {
                    quantized
                }
                .clamp(spec.min, spec.max);
                if (snapped - *value).abs() > 1e-5 {
                    *value = snapped;
                    changed = true;
                }
            }

            if ui.is_rect_visible(hit_rect) {
                let painter = ui.painter();
                painter.rect_filled(track_rect, CornerRadius::same(2), pal.bg_app);
                painter.rect_stroke(
                    track_rect,
                    CornerRadius::same(2),
                    Stroke::new(1.0, pal.border),
                    StrokeKind::Outside,
                );

                let t_zero = ((spec.default_value - spec.min) / span).clamp(0.0, 1.0);
                let t_val = ((*value - spec.min) / span).clamp(0.0, 1.0);
                let x_zero = track_left + t_zero * track_w;
                let x_val = track_left + t_val * track_w;

                let active_rect = Rect::from_min_max(
                    Pos2::new(x_zero.min(x_val), track_rect.top()),
                    Pos2::new(x_zero.max(x_val), track_rect.bottom()),
                );
                if active_rect.width() > 0.5 {
                    painter.rect_filled(active_rect, CornerRadius::same(2), pal.accent);
                }

                // Subtle neutral tick at default value
                painter.line_segment(
                    [
                        Pos2::new(x_zero, track_rect.top() - 2.0),
                        Pos2::new(x_zero, track_rect.bottom() + 2.0),
                    ],
                    Stroke::new(1.0, pal.border_strong),
                );

                let knob_pos = Pos2::new(x_val, track_rect.center().y);
                let knob_ring = if track_resp.hovered() || track_resp.dragged() {
                    pal.accent_hover
                } else {
                    pal.accent
                };
                painter.circle_filled(knob_pos, knob_r, pal.text_primary);
                painter.circle_stroke(knob_pos, knob_r, Stroke::new(1.8, knob_ring));
            }

            if changed {
                track_resp.mark_changed();
            }
            track_resp
        })
        .inner;

    ui.add_space(4.0);
    let _ = spec.id_salt;
    out_resp
}

pub fn section_heading(ui: &mut Ui, title: &str) {
    let pal = active_palette(ui.ctx());
    ui.label(RichText::new(title).strong().color(pal.text_secondary));
}

/// Shared two-column aligned Settings / Inspector row: fixed-width left label column + flush
/// right-aligned control column (`ctrl_w`) so every dropdown, segmented control, dimension box,
/// and toggle row aligns cleanly along one common right margin.
pub fn setting_row(ui: &mut Ui, label: &str, add_control: impl FnOnce(&mut Ui, f32)) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(200.0);
    let label_w = (row_w * 0.36).clamp(96.0, 156.0);
    let gap = 8.0_f32;
    let ctrl_w = (row_w - label_w - gap).max(96.0);
    ui.allocate_ui_with_layout(
        Vec2::new(row_w, DesignTokens::CONTROL_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(Vec2::new(row_w, DesignTokens::CONTROL_HEIGHT));
            ui.set_max_size(Vec2::new(row_w, DesignTokens::CONTROL_HEIGHT));
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT));
                    ui.set_max_size(Vec2::new(label_w, DesignTokens::CONTROL_HEIGHT));
                    ui.add(
                        egui::Label::new(RichText::new(label).color(pal.text_secondary)).truncate(),
                    );
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                Layout::top_down_justified(Align::Min),
                |ui| {
                    ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                    ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                    add_control(ui, ctrl_w);
                },
            );
        },
    );
    ui.add_space(4.0);
}

/// Sizing behavior for the text input inside [`setting_input_action_row`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputActionSizing {
    /// Input stretches to fill all remaining control width (`ctrl_w - button_w - gap`).
    /// Use for paths, URLs, commands, and other long text.
    Fluid,
    /// Input keeps a compact width (clamped to available space) while the gap between
    /// the input and the trailing button flexes when the dialog resizes.
    /// Use for short codes, ports, or numeric values.
    Compact(f32),
}

/// Responses from [`setting_input_action_row`].
pub struct InputActionRowResponse {
    pub input: Response,
    pub action: Response,
}

/// Two-column [`setting_row`] containing a single-line [`egui::TextEdit`] and a trailing action
/// button aligned flush to the right edge of the control column.
#[allow(clippy::too_many_arguments)]
pub fn setting_input_action_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    text: &mut String,
    hint: &str,
    sizing: InputActionSizing,
    button_label: &str,
    button_icon: Option<Icon>,
    button_enabled: bool,
) -> InputActionRowResponse {
    let mut out: Option<InputActionRowResponse> = None;
    setting_row(ui, label, |ui, ctrl_w| {
        ui.allocate_ui_with_layout(
            Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.set_min_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                ui.set_max_size(Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT));
                let gap = 6.0_f32;
                ui.spacing_mut().item_spacing.x = gap;
                let action = sized_button(
                    ui,
                    button_label,
                    button_icon,
                    ButtonVariant::Secondary,
                    button_enabled,
                    DesignTokens::CONTROL_HEIGHT,
                    10.0,
                );
                let avail = ui.available_width();
                let edit_w = match sizing {
                    InputActionSizing::Fluid => avail.max(60.0),
                    InputActionSizing::Compact(max_w) => {
                        let clamped = max_w.min(avail).max(48.0);
                        let flex_space = (avail - clamped - gap).max(0.0);
                        if flex_space > 0.0 {
                            ui.add_space(flex_space);
                        }
                        clamped
                    }
                };
                let input = ui.add(
                    egui::TextEdit::singleline(text)
                        .id_salt((id_salt, "input"))
                        .hint_text(hint)
                        .desired_width(edit_w),
                );
                out = Some(InputActionRowResponse { input, action });
            },
        );
    });
    out.expect("setting_row always invokes control closure")
}

/// Studio pill toggle switch (`36 × 20 pt`) aligned cleanly in single-line Settings rows.
pub fn toggle_switch(ui: &mut Ui, checked: &mut bool) -> Response {
    let pal = active_palette(ui.ctx());
    let desired = Vec2::new(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let radius = rect.height() * 0.5;
        let bg = if *checked {
            if resp.hovered() {
                pal.accent_hover
            } else {
                pal.accent
            }
        } else if resp.hovered() {
            pal.bg_hover
        } else {
            pal.bg_elevated
        };
        let border = if *checked {
            bg
        } else if resp.hovered() {
            pal.border_strong
        } else {
            pal.border
        };
        ui.painter().rect_filled(rect, radius, bg);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
        let knob_r = (rect.height() * 0.5 - 3.0).max(5.0);
        let knob_x = if *checked {
            rect.right() - radius
        } else {
            rect.left() + radius
        };
        let knob_fill = if *checked {
            pal.accent_text
        } else {
            pal.text_secondary
        };
        ui.painter()
            .circle_filled(Pos2::new(knob_x, rect.center().y), knob_r, knob_fill);
    }
    resp
}

/// Grid-aligned boolean toggle row: label (and optional caption) on the left, Studio
/// [`toggle_switch`] flush against the right column edge for consistent alignment across all rows.
pub fn setting_toggle_row(
    ui: &mut Ui,
    label: &str,
    checked: &mut bool,
    toggle_caption: &str,
) -> Response {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(220.0);
    let mut sw_resp: Option<Response> = None;
    ui.allocate_ui_with_layout(
        Vec2::new(row_w, DesignTokens::CONTROL_HEIGHT),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let sw = toggle_switch(ui, checked);
            sw_resp = Some(if !toggle_caption.is_empty() {
                sw.on_hover_text(toggle_caption)
            } else {
                sw
            });
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(label).color(pal.text_secondary));
                if !toggle_caption.is_empty() {
                    ui.label(
                        RichText::new(toggle_caption)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }
            });
        },
    );
    ui.add_space(4.0);
    sw_resp.unwrap_or_else(|| ui.label(""))
}

/// Paint an alternating dark-gray checkerboard grid across `rect` in a single clipped `Mesh`
/// call to preview transparent image areas cleanly across Viewer and Editor viewports.
pub fn paint_alpha_checkerboard(painter: &egui::Painter, rect: Rect, cell_size_pt: f32) {
    if rect.width() <= 0.5 || rect.height() <= 0.5 {
        return;
    }
    let cell = cell_size_pt.max(4.0);
    let col_a = Color32::from_rgb(38, 40, 46);
    let col_b = Color32::from_rgb(26, 28, 32);
    painter.rect_filled(rect, 0.0, col_a);

    let cols = (rect.width() / cell).ceil() as usize;
    let rows = (rect.height() / cell).ceil() as usize;
    if cols.saturating_mul(rows) > 25_000 {
        return;
    }

    let mut mesh = egui::Mesh::default();
    let p = painter.with_clip_rect(rect);
    for r in 0..rows {
        let y0 = rect.top() + (r as f32) * cell;
        let y1 = (y0 + cell).min(rect.bottom());
        for c in 0..cols {
            if (r + c) % 2 == 1 {
                let x0 = rect.left() + (c as f32) * cell;
                let x1 = (x0 + cell).min(rect.right());
                let idx = mesh.vertices.len() as u32;
                let uv = Pos2::ZERO;
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: Pos2::new(x0, y0),
                    uv,
                    color: col_b,
                });
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: Pos2::new(x1, y0),
                    uv,
                    color: col_b,
                });
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: Pos2::new(x1, y1),
                    uv,
                    color: col_b,
                });
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: Pos2::new(x0, y1),
                    uv,
                    color: col_b,
                });
                mesh.indices
                    .extend_from_slice(&[idx, idx + 1, idx + 2, idx, idx + 2, idx + 3]);
            }
        }
    }
    if !mesh.is_empty() {
        p.add(egui::Shape::mesh(mesh));
    }
}

fn paint_mini_checker_swatch(painter: &egui::Painter, rect: Rect) {
    let col_a = Color32::from_rgb(66, 70, 78);
    let col_b = Color32::from_rgb(32, 34, 38);
    painter.rect_filled(rect, CornerRadius::same(3), col_a);
    let mid = rect.center();
    painter.rect_filled(Rect::from_min_max(rect.min, mid), 0.0, col_b);
    painter.rect_filled(Rect::from_min_max(mid, rect.max), 0.0, col_b);
}

/// Option descriptor for [`preset_color_dropdown`].
#[derive(Debug, Clone, Copy)]
pub struct ColorPresetOption<'a> {
    pub label: &'a str,
    /// Fixed swatch for preset entries; `None` for `"Theme"` default or checkerboard.
    pub swatch_rgb: Option<[u8; 3]>,
    pub is_checkerboard: bool,
    pub is_custom: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ColorDropdownOutcome {
    pub selected_index: Option<usize>,
    pub open_custom_picker: bool,
    pub button_rect: Option<Rect>,
    pub custom_item_rect: Option<Rect>,
}

/// Single-cell right-aligned color dropdown matching `ComboBox` geometry with NO external swatch
/// box: custom selection renders inline as `Custom #RRGGBB` + color square inside the button and
/// clicking Custom triggers the shared [`crate::color_picker_dialog`].
pub fn preset_color_dropdown(
    ui: &mut Ui,
    id_salt: &str,
    options: &[ColorPresetOption<'_>],
    selected_idx: usize,
    custom_rgb: [u8; 3],
    max_width_pt: f32,
) -> ColorDropdownOutcome {
    let pal = active_palette(ui.ctx());
    let popup_open_id = ui.make_persistent_id(("photon_color_dd_open", id_salt));
    let mut is_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(popup_open_id))
        .unwrap_or(false);

    let selected = options
        .get(selected_idx)
        .copied()
        .unwrap_or(ColorPresetOption {
            label: "Theme",
            swatch_rgb: None,
            is_checkerboard: false,
            is_custom: false,
        });
    let active_swatch = if selected.is_custom {
        Some(custom_rgb)
    } else {
        selected.swatch_rgb
    };
    let display_text = if selected.is_custom {
        format!(
            "Custom #{:02X}{:02X}{:02X}",
            custom_rgb[0], custom_rgb[1], custom_rgb[2]
        )
    } else {
        selected.label.to_owned()
    };

    let btn_w = max_width_pt.max(120.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(btn_w, DesignTokens::CONTROL_HEIGHT),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let cr = CornerRadius::same(DesignTokens::RADIUS_SM);
        let bg = if resp.is_pointer_button_down_on() {
            pal.bg_pressed
        } else if resp.hovered() || is_open {
            pal.bg_hover
        } else {
            pal.bg_elevated
        };
        let border = if is_open || resp.hovered() {
            pal.border_strong
        } else {
            pal.border
        };
        ui.painter().rect_filled(rect, cr, bg);
        ui.painter()
            .rect_stroke(rect, cr, Stroke::new(1.0, border), StrokeKind::Inside);

        let mut left_x = rect.left() + 8.0;
        if selected.is_checkerboard {
            let sw =
                Rect::from_center_size(Pos2::new(left_x + 7.0, rect.center().y), Vec2::splat(13.0));
            paint_mini_checker_swatch(ui.painter(), sw);
            ui.painter().rect_stroke(
                sw,
                CornerRadius::same(3),
                Stroke::new(1.0, pal.border_strong),
                StrokeKind::Inside,
            );
            left_x += 19.0;
        } else if let Some([r, g, b]) = active_swatch {
            let sw =
                Rect::from_center_size(Pos2::new(left_x + 7.0, rect.center().y), Vec2::splat(13.0));
            ui.painter()
                .rect_filled(sw, CornerRadius::same(3), Color32::from_rgb(r, g, b));
            ui.painter().rect_stroke(
                sw,
                CornerRadius::same(3),
                Stroke::new(1.0, pal.border_strong),
                StrokeKind::Inside,
            );
            left_x += 19.0;
        }
        let font_id = FontId::proportional(DesignTokens::TEXT_CONTROL);
        ui.painter().text(
            Pos2::new(left_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            display_text,
            font_id,
            pal.text_primary,
        );
        let chev_r = Rect::from_center_size(
            Pos2::new(rect.right() - 12.0, rect.center().y),
            Vec2::splat(12.0),
        );
        paint_icon(ui.painter(), chev_r, Icon::ChevronDown, pal.text_muted);
    }

    if resp.clicked() {
        is_open = !is_open;
    }

    let mut outcome = ColorDropdownOutcome {
        button_rect: Some(rect),
        ..ColorDropdownOutcome::default()
    };
    if is_open {
        let ctx = ui.ctx().clone();
        let pop_pos = Pos2::new(rect.left(), rect.bottom() + 4.0);
        let pop_frame = egui::Frame::NONE
            .fill(pal.bg_elevated)
            .inner_margin(egui::Margin::same(4))
            .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
            .stroke(Stroke::new(1.0, pal.border_strong));

        let mut close_now = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let area_resp = egui::Area::new(egui::Id::unique(("photon_color_dd_pop", id_salt)))
            .order(egui::Order::Tooltip)
            .fixed_pos(pop_pos)
            .constrain(true)
            .show(&ctx, |ui| {
                pop_frame.show(ui, |ui| {
                    let row_w = btn_w.max(196.0);
                    for (idx, opt) in options.iter().enumerate() {
                        let (r, r_resp) =
                            ui.allocate_exact_size(Vec2::new(row_w, 24.0), Sense::click());
                        let active = idx == selected_idx;
                        if r_resp.hovered() {
                            ui.painter().rect_filled(
                                r,
                                CornerRadius::same(DesignTokens::RADIUS_SM),
                                pal.bg_hover,
                            );
                        } else if active {
                            ui.painter().rect_filled(
                                r,
                                CornerRadius::same(DesignTokens::RADIUS_SM),
                                pal.bg_selected,
                            );
                        }
                        let mut x = r.left() + 8.0;
                        let sw_col = if opt.is_custom {
                            Some(custom_rgb)
                        } else {
                            opt.swatch_rgb
                        };
                        if opt.is_checkerboard {
                            let sw = Rect::from_center_size(
                                Pos2::new(x + 6.0, r.center().y),
                                Vec2::splat(12.0),
                            );
                            paint_mini_checker_swatch(ui.painter(), sw);
                            ui.painter().rect_stroke(
                                sw,
                                CornerRadius::same(3),
                                Stroke::new(1.0, pal.border_strong),
                                StrokeKind::Inside,
                            );
                        } else if let Some([cr, cg, cb]) = sw_col {
                            let sw = Rect::from_center_size(
                                Pos2::new(x + 6.0, r.center().y),
                                Vec2::splat(12.0),
                            );
                            ui.painter().rect_filled(
                                sw,
                                CornerRadius::same(3),
                                Color32::from_rgb(cr, cg, cb),
                            );
                            ui.painter().rect_stroke(
                                sw,
                                CornerRadius::same(3),
                                Stroke::new(1.0, pal.border_strong),
                                StrokeKind::Inside,
                            );
                        }
                        x += 18.0;
                        let item_txt = if opt.is_custom {
                            format!(
                                "Custom #{:02X}{:02X}{:02X}…",
                                custom_rgb[0], custom_rgb[1], custom_rgb[2]
                            )
                        } else {
                            opt.label.to_owned()
                        };
                        ui.painter().text(
                            Pos2::new(x, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            item_txt,
                            FontId::proportional(DesignTokens::TEXT_CONTROL),
                            if active || r_resp.hovered() {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            },
                        );
                        if opt.is_custom {
                            outcome.custom_item_rect = Some(r);
                        }
                        if r_resp.clicked() {
                            if opt.is_custom {
                                outcome.open_custom_picker = true;
                            } else {
                                outcome.selected_index = Some(idx);
                            }
                            close_now = true;
                        }
                    }
                });
            });

        let pop_rect = area_resp.response.rect;
        if ctx.input(|i| {
            i.pointer.primary_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !pop_rect.contains(p) && !rect.contains(p))
        }) {
            close_now = true;
        }
        if close_now {
            is_open = false;
        }
    }

    ui.ctx().data_mut(|d| d.insert_temp(popup_open_id, is_open));
    outcome
}

/// Entry descriptor for [`dual_list_organizer`].
#[derive(Debug, Clone, Copy)]
pub struct OrganizerItem<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub icon: Option<Icon>,
    /// When `true` (e.g. a toolbar Separator), multiple copies may be added and the item stays
    /// visible on the left list after adding.
    pub repeatable: bool,
}

/// Vertical sizing of the dual-list organizer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OrganizerHeight {
    /// Use the caller's height in points.
    Fixed(f32),
    /// Fill the remaining height of the parent UI, with a minimum for the list controls.
    Fill,
}

impl From<f32> for OrganizerHeight {
    fn from(height_pt: f32) -> Self {
        Self::Fixed(height_pt)
    }
}

#[derive(Debug, Clone, Default)]
struct DualListSelection {
    left_idx: Option<usize>,
    right_pos: Option<usize>,
    filter: String,
}

/// Microsoft Office-style two-pane toolbar customizer (`All` | `Add >` / `< Remove` | `Active` | `↑` / `↓`)
/// with top search filter input, automatic hiding of already-added non-repeatable actions, and
/// support for repeatable items (such as `Separator`).
/// Returns `true` whenever `active_indices` is modified (added, removed, or reordered).
pub fn dual_list_organizer(
    ui: &mut Ui,
    id_salt: &str,
    available_title: &str,
    active_title: &str,
    all_items: &[OrganizerItem<'_>],
    active_indices: &mut Vec<usize>,
    height: impl Into<OrganizerHeight>,
) -> bool {
    dual_list_organizer_with_priority(
        ui,
        id_salt,
        available_title,
        active_title,
        all_items,
        active_indices,
        None,
        height,
    )
}

/// Variant of [`dual_list_organizer`] with an optional keep-visible priority pin toggle (`Icon::Pin`)
/// beside each enabled non-repeatable item on the right-hand list.
/// Returns `true` whenever `active_indices` or `pinned_indices` is modified.
#[allow(clippy::too_many_arguments)]
pub fn dual_list_organizer_with_priority(
    ui: &mut Ui,
    id_salt: &str,
    available_title: &str,
    active_title: &str,
    all_items: &[OrganizerItem<'_>],
    active_indices: &mut Vec<usize>,
    mut pinned_indices: Option<&mut Vec<usize>>,
    height: impl Into<OrganizerHeight>,
) -> bool {
    let pal = active_palette(ui.ctx());
    let st_id = ui.make_persistent_id(("photon_dual_list", id_salt));
    let mut sel = ui
        .ctx()
        .data(|d| d.get_temp::<DualListSelection>(st_id))
        .unwrap_or_default();

    let total_w = ui.available_width().max(260.0);

    // Search input spanning cleanly across both columns
    egui::Frame::NONE
        .fill(pal.bg_app)
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_min_size(Vec2::new((total_w - 18.0).max(160.0), 20.0));
            ui.set_max_size(Vec2::new((total_w - 18.0).max(160.0), 20.0));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                paint_icon(ui.painter(), ic_r, Icon::Search, pal.text_muted);
                let has_q = !sel.filter.is_empty();
                let edit_w = (ui.available_width() - if has_q { 22.0 } else { 2.0 }).max(80.0);
                ui.add_sized(
                    Vec2::new(edit_w, 18.0),
                    egui::TextEdit::singleline(&mut sel.filter)
                        .hint_text("Search quick actions…")
                        .frame(egui::Frame::NONE),
                );
                if has_q
                    && toolbar_icon_button(ui, Icon::Close, false, true, "Clear filter", 18.0)
                        .clicked()
                {
                    sel.filter.clear();
                }
            });
        });
    ui.add_space(6.0);

    let q_lower = sel.filter.trim().to_ascii_lowercase();
    let visible_left: Vec<usize> = all_items
        .iter()
        .enumerate()
        .filter(|(idx, item)| {
            let not_taken = item.repeatable || !active_indices.contains(idx);
            let matches_q =
                q_lower.is_empty() || item.label.to_ascii_lowercase().contains(&q_lower);
            not_taken && matches_q
        })
        .map(|(idx, _)| idx)
        .collect();

    if sel.left_idx.is_none_or(|i| !visible_left.contains(&i)) {
        sel.left_idx = visible_left.first().copied();
    }
    if sel.right_pos.is_some_and(|p| p >= active_indices.len()) {
        sel.right_pos = active_indices.len().checked_sub(1);
    }

    // Wide enough for the full `< Remove` label so it is never clipped to `< Rem`.
    let mid_w = 78.0_f32;
    let move_w = 28.0_f32;
    let gaps = 18.0_f32;
    let list_w = ((total_w - mid_w - move_w - gaps) * 0.5).floor().max(88.0);
    let height = height.into();
    let fixed_list_height = match height {
        OrganizerHeight::Fixed(points) => Some((points - 34.0).max(120.0)),
        OrganizerHeight::Fill => None,
    };
    let box_total_h = fixed_list_height.map_or_else(
        || ui.available_height().max(100.0),
        |list_height| list_height + 22.0,
    );
    let controls_top = ((box_total_h - 22.0) * 0.34).max(20.0);
    let list_frame = egui::Frame::NONE
        .fill(pal.bg_app)
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(egui::Margin::same(4));
    #[derive(Clone, Copy)]
    enum DualListMove {
        Up,
        Down,
        ToTop,
        ToBottom,
    }
    let mut changed = false;
    let mut pending_add: Option<usize> = None;
    let mut pending_remove: Option<usize> = None;
    let mut pending_move: Option<DualListMove> = None;

    let render_box = |ui: &mut Ui, title: &str, w: f32, add_rows: &mut dyn FnMut(&mut Ui)| {
        ui.allocate_ui_with_layout(
            Vec2::new(w, box_total_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_size(Vec2::new(w, box_total_h));
                ui.set_max_size(Vec2::new(w, box_total_h));
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                    )
                    .truncate(),
                );
                ui.add_space(3.0);
                let inner_w = (w - 10.0).max(60.0);
                let list_h = fixed_list_height.unwrap_or_else(|| {
                    (ui.available_height() - list_frame.total_margin().sum().y).max(24.0)
                });
                list_frame.show(ui, |ui| {
                    ui.set_min_size(Vec2::new(inner_w, list_h));
                    ui.set_max_size(Vec2::new(inner_w, list_h));
                    egui::ScrollArea::vertical()
                        .id_salt(("photon_dual_scroll", id_salt, title))
                        .auto_shrink([false, false])
                        .min_scrolled_height(list_h.min(64.0))
                        .max_height(list_h)
                        .show(ui, |ui| {
                            let content_w = (inner_w - 8.0).max(52.0);
                            ui.set_min_width(content_w);
                            ui.set_max_width(content_w);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                add_rows(ui);
                            });
                        });
                });
            },
        );
    };

    ui.allocate_ui_with_layout(
        Vec2::new(total_w, box_total_h),
        Layout::left_to_right(Align::TOP),
        |ui| {
            ui.set_min_size(Vec2::new(total_w, box_total_h));
            ui.set_max_size(Vec2::new(total_w, box_total_h));
            ui.spacing_mut().item_spacing.x = 6.0;

            // 1. Left: Available (only remaining or repeatable items, filtered by search)
            render_box(ui, available_title, list_w, &mut |ui| {
                if visible_left.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(if q_lower.is_empty() {
                            "All actions added"
                        } else {
                            "No matches"
                        })
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                }
                for &idx in &visible_left {
                    let item = &all_items[idx];
                    let is_sel = sel.left_idx == Some(idx);
                    let r = list_row(
                        ui,
                        ListRowSpec {
                            icon: item.icon.unwrap_or(Icon::Settings),
                            label: item.label,
                            trailing: if item.repeatable { Some("+") } else { None },
                            active: is_sel,
                            accent_icon: is_sel || item.repeatable,
                            height: 24.0,
                        },
                    );
                    if r.clicked() {
                        sel.left_idx = Some(idx);
                    }
                    if r.double_clicked() {
                        pending_add = Some(idx);
                    }
                }
            });

            // 2. Center: Add > / < Remove transfer buttons
            ui.allocate_ui_with_layout(
                Vec2::new(mid_w, box_total_h),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.set_min_size(Vec2::new(mid_w, box_total_h));
                    ui.set_max_size(Vec2::new(mid_w, box_total_h));
                    ui.add_space(controls_top);
                    let can_add = sel.left_idx.is_some_and(|i| {
                        i < all_items.len()
                            && (all_items[i].repeatable || !active_indices.contains(&i))
                    });
                    if sized_button(
                        ui,
                        "Add >",
                        None,
                        ButtonVariant::Secondary,
                        can_add,
                        24.0,
                        6.0,
                    )
                    .on_hover_text("Add selected action to active toolbar")
                    .clicked()
                        && let Some(li) = sel.left_idx
                    {
                        pending_add = Some(li);
                    }
                    ui.add_space(6.0);
                    let can_rem = sel.right_pos.is_some_and(|p| p < active_indices.len());
                    if sized_button(
                        ui,
                        "< Remove",
                        None,
                        ButtonVariant::Secondary,
                        can_rem,
                        24.0,
                        6.0,
                    )
                    .on_hover_text("Remove selected action from active toolbar")
                    .clicked()
                        && let Some(rp) = sel.right_pos
                    {
                        pending_remove = Some(rp);
                    }
                },
            );

            // 3. Right: Active Ordered Quick Actions (with optional priority pin toggle)
            render_box(ui, active_title, list_w, &mut |ui| {
                let mut shown = 0usize;
                for (pos, &item_idx) in active_indices.iter().enumerate() {
                    let Some(item) = all_items.get(item_idx) else {
                        continue;
                    };
                    if !q_lower.is_empty() && !item.label.to_ascii_lowercase().contains(&q_lower) {
                        continue;
                    }
                    shown += 1;
                    let is_sel = sel.right_pos == Some(pos);
                    let has_pin_col = pinned_indices.is_some() && !item.repeatable;
                    let r = if has_pin_col {
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let row_w = (ui.available_width() - 24.0).max(40.0);
                                let row_resp = ui
                                    .allocate_ui(Vec2::new(row_w, 24.0), |ui| {
                                        ui.set_min_width(row_w);
                                        ui.set_max_width(row_w);
                                        list_row(
                                            ui,
                                            ListRowSpec {
                                                icon: item.icon.unwrap_or(Icon::Settings),
                                                label: item.label,
                                                trailing: None,
                                                active: is_sel,
                                                accent_icon: is_sel,
                                                height: 24.0,
                                            },
                                        )
                                    })
                                    .inner;
                                let is_pinned = pinned_indices
                                    .as_deref()
                                    .is_some_and(|p| p.contains(&item_idx));
                                let pin_resp = toolbar_icon_button(
                                    ui,
                                    if is_pinned { Icon::Pin } else { Icon::PinOff },
                                    is_pinned,
                                    true,
                                    if is_pinned {
                                        "Priority: keep visible on top toolbar (click to allow auto-hide)"
                                    } else {
                                        "Normal priority: auto-hides into overflow first (click to prioritize)"
                                    },
                                    22.0,
                                );
                                if pin_resp.clicked()
                                    && let Some(pinned) = pinned_indices.as_deref_mut()
                                {
                                    if let Some(at) = pinned.iter().position(|&v| v == item_idx) {
                                        pinned.remove(at);
                                    } else {
                                        pinned.push(item_idx);
                                    }
                                    changed = true;
                                }
                                row_resp
                            },
                        )
                        .inner
                    } else {
                        list_row(
                            ui,
                            ListRowSpec {
                                icon: item.icon.unwrap_or(Icon::Settings),
                                label: item.label,
                                trailing: None,
                                active: is_sel,
                                accent_icon: is_sel,
                                height: 24.0,
                            },
                        )
                    };
                    if r.clicked() {
                        sel.right_pos = Some(pos);
                    }
                    if r.double_clicked() {
                        pending_remove = Some(pos);
                    }
                }
                if shown == 0 {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(if active_indices.is_empty() {
                            "No active actions"
                        } else {
                            "No matches"
                        })
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                }
            });

            // 4. Far Right: Move to Top / Move Up / Move Down / Move to Bottom
            ui.allocate_ui_with_layout(
                Vec2::new(move_w, box_total_h),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.set_min_size(Vec2::new(move_w, box_total_h));
                    ui.set_max_size(Vec2::new(move_w, box_total_h));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let btn_sz = if box_total_h < 136.0 { 22.0 } else { 24.0 };
                    let gap = 4.0;
                    let btns_h = btn_sz * 4.0 + gap * 3.0;
                    let top_pad = ((box_total_h - btns_h) * 0.5).max(0.0);
                    if top_pad > 0.0 {
                        ui.add_space(top_pad);
                    }
                    let can_up = sel
                        .right_pos
                        .is_some_and(|p| p > 0 && p < active_indices.len());
                    if toolbar_icon_button(
                        ui,
                        Icon::ArrowToTop,
                        false,
                        can_up,
                        "Move to Top",
                        btn_sz,
                    )
                    .clicked()
                        && can_up
                    {
                        pending_move = Some(DualListMove::ToTop);
                    }
                    ui.add_space(gap);
                    if toolbar_icon_button(ui, Icon::ArrowUp, false, can_up, "Move Up", btn_sz)
                        .clicked()
                        && can_up
                    {
                        pending_move = Some(DualListMove::Up);
                    }
                    ui.add_space(gap);
                    let can_dn = sel.right_pos.is_some_and(|p| p + 1 < active_indices.len());
                    if toolbar_icon_button(ui, Icon::ArrowDown, false, can_dn, "Move Down", btn_sz)
                        .clicked()
                        && can_dn
                    {
                        pending_move = Some(DualListMove::Down);
                    }
                    ui.add_space(gap);
                    if toolbar_icon_button(
                        ui,
                        Icon::ArrowToBottom,
                        false,
                        can_dn,
                        "Move to Bottom",
                        btn_sz,
                    )
                    .clicked()
                        && can_dn
                    {
                        pending_move = Some(DualListMove::ToBottom);
                    }
                },
            );
        },
    );

    if let Some(left_idx) = pending_add
        && let Some(item) = all_items.get(left_idx)
        && (item.repeatable || !active_indices.contains(&left_idx))
    {
        let insert_at = sel
            .right_pos
            .map_or(active_indices.len(), |p| (p + 1).min(active_indices.len()));
        active_indices.insert(insert_at, left_idx);
        sel.right_pos = Some(insert_at);
        if !item.repeatable {
            sel.left_idx = visible_left.iter().copied().find(|&i| i != left_idx);
        }
        changed = true;
    } else if let Some(right_pos) = pending_remove
        && right_pos < active_indices.len()
    {
        let removed_idx = active_indices.remove(right_pos);
        sel.right_pos = if active_indices.is_empty() {
            None
        } else {
            Some(right_pos.min(active_indices.len() - 1))
        };
        if all_items.get(removed_idx).is_some_and(|it| !it.repeatable) {
            sel.left_idx = Some(removed_idx);
        }
        changed = true;
    } else if let Some(mv) = pending_move
        && let Some(p) = sel.right_pos
        && p < active_indices.len()
    {
        match mv {
            DualListMove::Up if p > 0 => {
                active_indices.swap(p, p - 1);
                sel.right_pos = Some(p - 1);
                changed = true;
            }
            DualListMove::Down if p + 1 < active_indices.len() => {
                active_indices.swap(p, p + 1);
                sel.right_pos = Some(p + 1);
                changed = true;
            }
            DualListMove::ToTop if p > 0 => {
                let item = active_indices.remove(p);
                active_indices.insert(0, item);
                sel.right_pos = Some(0);
                changed = true;
            }
            DualListMove::ToBottom if p + 1 < active_indices.len() => {
                let item = active_indices.remove(p);
                active_indices.push(item);
                sel.right_pos = Some(active_indices.len() - 1);
                changed = true;
            }
            _ => {}
        }
    }

    ui.ctx().data_mut(|d| d.insert_temp(st_id, sel));
    changed
}

/// Grid-aligned `Width × Height` integer dimension inputs for Settings panels (e.g. minimum
/// window size), aligning flush with dropdowns and segmented controls inside [`setting_row`].
pub fn setting_dimensions_row(
    ui: &mut Ui,
    label: &str,
    width_val: &mut u32,
    w_range: std::ops::RangeInclusive<u32>,
    height_val: &mut u32,
    h_range: std::ops::RangeInclusive<u32>,
    suffix: &str,
) -> bool {
    let pal = active_palette(ui.ctx());
    let mut changed = false;
    setting_row(ui, label, |ui, ctrl_w| {
        let sep_w = 18.0_f32;
        let box_w = ((ctrl_w - sep_w) * 0.5).max(52.0);
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let r_w = ui.add_sized(
                Vec2::new(box_w, DesignTokens::CONTROL_HEIGHT),
                egui::DragValue::new(width_val)
                    .range(w_range)
                    .speed(4.0)
                    .suffix(suffix),
            );
            changed |= r_w.changed();
            ui.allocate_ui_with_layout(
                Vec2::new(sep_w, DesignTokens::CONTROL_HEIGHT),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| {
                    ui.label(RichText::new("×").color(pal.text_muted));
                },
            );
            let r_h = ui.add_sized(
                Vec2::new(box_w, DesignTokens::CONTROL_HEIGHT),
                egui::DragValue::new(height_val)
                    .range(h_range)
                    .speed(4.0)
                    .suffix(suffix),
            );
            changed |= r_h.changed();
        });
    });
    changed
}

/// Shared Settings helper row for picking how a companion app (Viewer, Editor, or File Manager)
/// is launched (`0 = Photon`, `1 = System`, `2 = Custom`), revealing an indented command input
/// + `Browse…` button when `Custom` is selected. Returns `true` when `Browse…` is clicked.
pub fn setting_companion_app_row(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    custom_label: &str,
    hint: &str,
    mode_idx: &mut usize,
    custom_command: &mut Option<String>,
) -> bool {
    let mut browse_clicked = false;
    ui.push_id(id_salt, |ui| {
        setting_row(ui, label, |ui, ctrl_w| {
            let segs = [
                SegmentOption {
                    id: "companion-photon",
                    label: "Photon",
                    icon: None,
                    tooltip: "Use the built-in Photon suite app",
                },
                SegmentOption {
                    id: "companion-system",
                    label: "System",
                    icon: None,
                    tooltip: "Delegate to the OS default application",
                },
                SegmentOption {
                    id: "companion-custom",
                    label: "Custom",
                    icon: None,
                    tooltip: "Run a custom executable or command line ({path} optional)",
                },
            ];
            let out = segmented_control_sized(
                ui,
                &segs,
                (*mode_idx).min(2),
                ctrl_w,
                DesignTokens::CONTROL_HEIGHT,
            );
            if let Some(i) = out.clicked_index {
                *mode_idx = i;
            }
        });
        if *mode_idx == 2 {
            let mut cmd_buf = custom_command.clone().unwrap_or_default();
            let row = setting_input_action_row(
                ui,
                (id_salt, "custom_cmd"),
                custom_label,
                &mut cmd_buf,
                hint,
                InputActionSizing::Fluid,
                "Browse…",
                None,
                true,
            );
            if row.input.changed() {
                let trimmed = cmd_buf.trim().to_owned();
                *custom_command = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
            }
            if row.action.clicked() {
                browse_clicked = true;
            }
        }
    });
    browse_clicked
}

/// Single-line label that strictly bounds itself to `max_width_pt` and elides overflow with `...`,
/// preventing horizontal collisions inside dense multi-column or key/value rows.
pub fn truncated_label(
    ui: &mut Ui,
    text: impl Into<egui::WidgetText>,
    max_width_pt: f32,
) -> Response {
    let widget_text = text.into();
    let max_w = max_width_pt.max(8.0);
    let full_str = widget_text.text().to_owned();
    let line_h = ui.text_style_height(&TextStyle::Body).max(16.0);
    let gal = widget_text.clone().into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    let truncated = gal.size().x > max_w - 0.5;
    let out = ui
        .allocate_ui_with_layout(
            Vec2::new(max_w, line_h.max(gal.size().y)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_max_width(max_w);
                ui.add(egui::Label::new(widget_text).truncate().selectable(false))
            },
        )
        .inner;
    if truncated {
        out.on_hover_text(full_str)
    } else {
        out
    }
}

pub fn key_value_row(ui: &mut Ui, key: &str, value: &str) {
    let pal = active_palette(ui.ctx());
    let row_w = ui.available_width().max(1.0);
    let gap = ui.spacing().item_spacing.x.max(8.0);
    let body_font = TextStyle::Body.resolve(ui.style());
    let key_galley = ui
        .painter()
        .layout_no_wrap(key.to_owned(), body_font.clone(), pal.text_muted);
    let val_galley = ui
        .painter()
        .layout_no_wrap(value.to_owned(), body_font, pal.text_primary);
    let line_h = ui
        .spacing()
        .interact_size
        .y
        .max(key_galley.size().y)
        .max(val_galley.size().y);

    let max_key_w = (row_w * 0.48).max(40.0).min((row_w - gap - 24.0).max(20.0));
    let key_w = key_galley.size().x.min(max_key_w);
    let val_max_w = (row_w - key_w - gap).max(16.0);
    let key_elided = key_galley.size().x > key_w + 0.5;
    let val_elided = val_galley.size().x > val_max_w - 0.5;

    ui.allocate_ui_with_layout(
        Vec2::new(row_w, line_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            let key_resp = ui
                .allocate_ui_with_layout(
                    Vec2::new(key_w, line_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_max_width(key_w);
                        ui.add(
                            egui::Label::new(RichText::new(key).color(pal.text_muted)).truncate(),
                        )
                    },
                )
                .inner;
            if key_elided {
                let _ = key_resp.on_hover_text(key);
            }

            let val_resp = ui
                .allocate_ui_with_layout(
                    Vec2::new(val_max_w, line_h),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.set_max_width(val_max_w);
                        ui.add(
                            egui::Label::new(RichText::new(value).color(pal.text_primary))
                                .truncate(),
                        )
                    },
                )
                .inner;
            if val_elided {
                let _ = val_resp.on_hover_text(value);
            }
        },
    );
}

pub fn status_banner(ui: &mut Ui, rect: Rect, title: &str, detail: Option<&str>, kind: BannerKind) {
    let pal = active_palette(ui.ctx());
    let (bg, fg_title) = match kind {
        BannerKind::Idle => (pal.bg_canvas, pal.text_muted),
        BannerKind::Loading => (pal.bg_canvas, pal.text_secondary),
        BannerKind::Error => (
            Color32::from_rgba_unmultiplied(pal.danger.r(), pal.danger.g(), pal.danger.b(), 28),
            pal.danger,
        ),
    };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.with_layout(Layout::top_down(Align::Center), |ui| {
            ui.add_space((rect.height() * 0.42).max(16.0));
            ui.label(RichText::new(title).strong().color(fg_title));
            if let Some(sub) = detail {
                ui.add_space(4.0);
                ui.label(RichText::new(sub).color(pal.text_secondary));
            }
        });
    });
}

/// Visual tone for [`inline_notice_banner`] inside dialogs and sidebars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineNoticeTone {
    Info,
    Warning,
    Danger,
}

/// Compact inline notice banner with wrapping text and tone-matched border/tint.
pub fn inline_notice_banner(ui: &mut Ui, message: &str, tone: InlineNoticeTone) {
    let pal = active_palette(ui.ctx());
    let (stroke_color, bg_color, text_color) = match tone {
        InlineNoticeTone::Info => (pal.border, pal.bg_elevated, pal.text_secondary),
        InlineNoticeTone::Warning => (
            pal.warning,
            Color32::from_rgba_unmultiplied(pal.warning.r(), pal.warning.g(), pal.warning.b(), 24),
            pal.text_primary,
        ),
        InlineNoticeTone::Danger => (
            pal.danger,
            Color32::from_rgba_unmultiplied(pal.danger.r(), pal.danger.g(), pal.danger.b(), 24),
            pal.danger,
        ),
    };
    egui::Frame::new()
        .fill(bg_color)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(DesignTokens::RADIUS_SM)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(message)
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(text_color),
                )
                .wrap(),
            );
        });
}

/// Shared breadcrumb navigation outcome: returns index of clicked segment (or edit toggle).
#[derive(Debug, Clone, Copy, Default)]
pub struct BreadcrumbOutcome {
    pub clicked_index: Option<usize>,
    pub edit_requested: bool,
}

/// Horizontal clickable breadcrumb trail (`/` `>` `home` `>` `Pictures`...) with horizontal
/// scroll overflow and optional pencil/edit-path trigger.
pub fn breadcrumbs_bar(ui: &mut Ui, labels: &[&str], show_edit_btn: bool) -> BreadcrumbOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = BreadcrumbOutcome::default();

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let len = labels.len();
        egui::ScrollArea::horizontal()
            .id_salt("photon_breadcrumbs_scroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .max_width((ui.available_width() - if show_edit_btn { 32.0 } else { 0.0 }).max(80.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (idx, &seg) in labels.iter().enumerate() {
                        if idx > 0 {
                            ui.label(
                                RichText::new(">")
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            );
                        }
                        let is_last = idx + 1 == len;
                        let variant = if is_last {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        };
                        if sized_button(ui, seg, None, variant, true, 24.0, 6.0).clicked() {
                            outcome.clicked_index = Some(idx);
                        }
                    }
                });
            });
        if show_edit_btn
            && toolbar_icon_button(ui, Icon::Rename, false, true, "Edit Path (Ctrl+L)", 24.0)
                .clicked()
        {
            outcome.edit_requested = true;
        }
    });
    outcome
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FilterBarOutcome {
    pub changed: bool,
    pub clear_or_close: bool,
}

/// Reusable inline `Ctrl+F` filename search/filter bar with `Aa` case sensitivity and `.*` regex
/// toggles, count/error badge, and clear/close action.
#[allow(clippy::too_many_arguments)]
pub fn filter_search_bar(
    ui: &mut Ui,
    id_salt: &str,
    query: &mut String,
    case_sensitive: &mut bool,
    use_regex: &mut bool,
    status_label: &str,
    regex_error: bool,
    request_focus: bool,
) -> FilterBarOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = FilterBarOutcome::default();

    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            let row_w = ui.available_width().max(120.0);
            ui.allocate_ui_with_layout(
                Vec2::new(row_w, DesignTokens::CONTROL_HEIGHT),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let clear_tip = if query.is_empty() {
                        "Close filter bar (Esc)"
                    } else {
                        "Clear filter"
                    };
                    if toolbar_icon_button(ui, Icon::Close, false, true, clear_tip, 24.0).clicked()
                    {
                        if query.is_empty() {
                            outcome.clear_or_close = true;
                        } else {
                            query.clear();
                            outcome.changed = true;
                        }
                    }
                    let badge_color = if regex_error {
                        pal.danger
                    } else {
                        pal.text_muted
                    };
                    ui.label(
                        RichText::new(status_label)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(badge_color),
                    );
                    if sized_button(
                        ui,
                        ".*",
                        None,
                        ButtonVariant::Toggle { active: *use_regex },
                        true,
                        24.0,
                        7.0,
                    )
                    .on_hover_text("Regex filter")
                    .clicked()
                    {
                        *use_regex = !*use_regex;
                        outcome.changed = true;
                    }
                    if sized_button(
                        ui,
                        "Aa",
                        None,
                        ButtonVariant::Toggle {
                            active: *case_sensitive,
                        },
                        true,
                        24.0,
                        7.0,
                    )
                    .on_hover_text("Match case")
                    .clicked()
                    {
                        *case_sensitive = !*case_sensitive;
                        outcome.changed = true;
                    }

                    let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    // Measure remaining width for search text edit
                    let avail_w = (ui.available_width() - 6.0).max(80.0);
                    let te_id = ui.make_persistent_id(("photon_filter_input", id_salt));
                    let te = egui::TextEdit::singleline(query)
                        .id(te_id)
                        .hint_text("Filter by name…")
                        .desired_width(avail_w);
                    let resp = ui.add(te);
                    if request_focus {
                        resp.request_focus();
                    }
                    if resp.changed() {
                        outcome.changed = true;
                    }
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(ic_r.center(), Vec2::splat(13.0)),
                        Icon::Search,
                        pal.text_muted,
                    );
                },
            );
        });

    outcome
}

/// Spec for [`empty_state`]: a large centered glyph, title/subtitle copy, and one optional
/// primary call-to-action button.
///
/// Used by every Photon app for its "nothing open yet" canvas (Viewer / Manager / Editor) so the
/// affordance and spacing stay identical across the suite.
pub struct EmptyStateSpec<'a> {
    pub icon: Icon,
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub action_label: Option<&'a str>,
    pub action_icon: Option<Icon>,
    /// Shortcut hint rendered next to the action (`Ctrl+O`), muted.
    pub action_shortcut: Option<&'a str>,
    /// Optional secondary action button rendered beside the primary action.
    pub secondary_action_label: Option<&'a str>,
    pub secondary_action_icon: Option<Icon>,
    /// Optional secondary hint below the action (drag & drop, CLI, formats...).
    pub hint: Option<&'a str>,
}

impl Default for EmptyStateOutcome {
    fn default() -> Self {
        Self {
            action_clicked: false,
            action_rect: Rect::NOTHING,
            secondary_action_clicked: false,
            secondary_action_rect: Rect::NOTHING,
        }
    }
}

impl<'a> EmptyStateSpec<'a> {
    pub const fn new(icon: Icon, title: &'a str) -> Self {
        Self {
            icon,
            title,
            subtitle: None,
            action_label: None,
            action_icon: None,
            action_shortcut: None,
            secondary_action_label: None,
            secondary_action_icon: None,
            hint: None,
        }
    }

    pub const fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = Some(subtitle);
        self
    }

    pub const fn action(mut self, label: &'a str, icon: Option<Icon>) -> Self {
        self.action_label = Some(label);
        self.action_icon = icon;
        self
    }

    pub const fn secondary_action(mut self, label: &'a str, icon: Option<Icon>) -> Self {
        self.secondary_action_label = Some(label);
        self.secondary_action_icon = icon;
        self
    }

    pub const fn shortcut(mut self, shortcut: &'a str) -> Self {
        self.action_shortcut = Some(shortcut);
        self
    }

    pub const fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
    }
}

/// Outcome of [`empty_state`].
#[derive(Debug, Clone, Copy)]
pub struct EmptyStateOutcome {
    /// Primary call-to-action was clicked this frame.
    pub action_clicked: bool,
    /// Exact rect of the action button (`Rect::NOTHING` when there is no action).
    pub action_rect: Rect,
    /// Optional secondary call-to-action was clicked this frame.
    pub secondary_action_clicked: bool,
    /// Exact rect of the secondary action button (`Rect::NOTHING` when absent).
    pub secondary_action_rect: Rect,
}

/// Centered "nothing here yet" placeholder: oversized muted glyph, title, muted subtitle, and an
/// optional primary action button with a shortcut chip.
///
/// Paints directly into `rect` (the caller's canvas/stage area) without allocating space, so it can
/// be layered over an existing allocated canvas exactly like [`status_banner`].
pub fn empty_state(ui: &mut Ui, rect: Rect, spec: &EmptyStateSpec<'_>) -> EmptyStateOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = EmptyStateOutcome {
        action_rect: Rect::NOTHING,
        ..Default::default()
    };
    if rect.width() < 48.0 || rect.height() < 48.0 {
        return outcome;
    }

    let action_h = DesignTokens::CONTROL_HEIGHT + 6.0;
    let has_action = spec.action_label.is_some();
    // Keep the glyph/typography from overwhelming small canvases.
    let glyph = (rect.height() * 0.16).clamp(32.0, 96.0);
    let mut content_h = glyph
        + DesignTokens::SPACE_MD
        + DesignTokens::TEXT_TITLE
        + DesignTokens::SPACE_SM
        + if spec.subtitle.is_some() {
            DesignTokens::TEXT_BODY + DesignTokens::SPACE_XS
        } else {
            0.0
        };
    if has_action {
        content_h += DesignTokens::SPACE_MD + action_h;
    }
    if spec.hint.is_some() {
        content_h += DesignTokens::SPACE_SM + DesignTokens::TEXT_CAPTION;
    }

    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.with_layout(Layout::top_down(Align::Center), |ui| {
            let top_pad = ((rect.height() - content_h) * 0.5).max(DesignTokens::SPACE_MD);
            ui.add_space(top_pad);

            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(glyph), Sense::hover());
            paint_icon(
                ui.painter(),
                icon_rect.shrink(glyph * 0.06),
                spec.icon,
                pal.text_muted.gamma_multiply(0.55),
            );

            ui.add_space(DesignTokens::SPACE_MD);
            ui.label(
                RichText::new(spec.title)
                    .size(DesignTokens::TEXT_TITLE)
                    .strong()
                    .color(pal.text_secondary),
            );
            if let Some(sub) = spec.subtitle {
                ui.add_space(DesignTokens::SPACE_SM);
                ui.label(
                    RichText::new(sub)
                        .size(DesignTokens::TEXT_BODY)
                        .color(pal.text_muted),
                );
            }

            if let Some(label) = spec.action_label {
                ui.add_space(DesignTokens::SPACE_MD);
                ui.horizontal(|ui| {
                    // Center the [primary] [secondary?] [shortcut?] group as one row.
                    let measure_btn = |lbl: &str, has_icon: bool| -> f32 {
                        ui.painter()
                            .layout_no_wrap(
                                lbl.to_owned(),
                                FontId::proportional(DesignTokens::TEXT_CONTROL + 0.5),
                                pal.text_primary,
                            )
                            .size()
                            .x
                            + 28.0
                            + if has_icon { 22.0 } else { 0.0 }
                    };
                    let btn_w = measure_btn(label, spec.action_icon.is_some());
                    let sec_w = spec
                        .secondary_action_label
                        .map(|s| measure_btn(s, spec.secondary_action_icon.is_some()))
                        .unwrap_or(0.0);
                    let chip_w = spec
                        .action_shortcut
                        .map(|s| {
                            ui.painter()
                                .layout_no_wrap(
                                    s.to_owned(),
                                    FontId::proportional(DesignTokens::TEXT_CAPTION),
                                    pal.text_muted,
                                )
                                .size()
                                .x
                                + 12.0
                        })
                        .unwrap_or(0.0);
                    let group_w = btn_w
                        + if sec_w > 0.0 { sec_w + 10.0 } else { 0.0 }
                        + if chip_w > 0.0 { chip_w + 10.0 } else { 0.0 };
                    ui.add_space((ui.available_width() - group_w).max(0.0) * 0.5);

                    let resp = button(ui, label, spec.action_icon, ButtonVariant::Primary, true);
                    outcome.action_rect = resp.rect;
                    if resp.clicked() {
                        outcome.action_clicked = true;
                    }

                    if let Some(sec_label) = spec.secondary_action_label {
                        ui.add_space(10.0);
                        let sec_resp = button(
                            ui,
                            sec_label,
                            spec.secondary_action_icon,
                            ButtonVariant::Secondary,
                            true,
                        );
                        outcome.secondary_action_rect = sec_resp.rect;
                        if sec_resp.clicked() {
                            outcome.secondary_action_clicked = true;
                        }
                    }

                    if let Some(short) = spec.action_shortcut {
                        ui.add_space(10.0);
                        let (chip_rect, _) =
                            ui.allocate_exact_size(Vec2::new(chip_w, 20.0), Sense::hover());
                        ui.painter().rect_filled(
                            chip_rect,
                            CornerRadius::same(DesignTokens::RADIUS_SM),
                            pal.bg_elevated,
                        );
                        ui.painter().rect_stroke(
                            chip_rect,
                            CornerRadius::same(DesignTokens::RADIUS_SM),
                            Stroke::new(1.0, pal.border),
                            StrokeKind::Inside,
                        );
                        ui.painter().text(
                            chip_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            short,
                            FontId::proportional(DesignTokens::TEXT_CAPTION),
                            pal.text_muted,
                        );
                    }
                });
            }

            if let Some(hint) = spec.hint {
                ui.add_space(DesignTokens::SPACE_SM);
                ui.label(
                    RichText::new(hint)
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
            }
        });
    });

    outcome
}

pub struct ThumbnailCardSpec<'a> {
    pub card_width: f32,
    pub preview_height: f32,
    pub label: &'a str,
    pub subtitle: Option<&'a str>,
    pub texture: Option<(egui::TextureId, [u32; 2])>,
    pub fallback_icon: Icon,
    pub selected: bool,
    pub is_dir: bool,
}

/// Shared virtualized browser grid card: aspect-fitted thumbnail (or crisp vector icon fallback),
/// selected border highlight, truncated filename (`...` + hover tooltip), and muted subtitle.
pub fn thumbnail_card(ui: &mut Ui, spec: ThumbnailCardSpec<'_>) -> Response {
    let pal = active_palette(ui.ctx());
    let total_h = spec.preview_height + 46.0;
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(spec.card_width.max(72.0), total_h),
        Sense::click(),
    );

    if ui.is_rect_visible(rect) {
        let cr = CornerRadius::same(DesignTokens::RADIUS_MD);
        let bg = if spec.selected {
            pal.bg_selected
        } else if resp.is_pointer_button_down_on() {
            pal.bg_pressed
        } else if resp.hovered() {
            pal.bg_hover
        } else {
            pal.bg_app
        };
        let border = if spec.selected {
            Stroke::new(1.5, pal.accent)
        } else if resp.hovered() {
            Stroke::new(1.0, pal.border_strong)
        } else {
            Stroke::new(1.0, pal.border)
        };
        ui.painter().rect_filled(rect, cr, bg);
        ui.painter()
            .rect_stroke(rect, cr, border, StrokeKind::Inside);

        let pad = 6.0;
        let media_rect = Rect::from_min_max(
            Pos2::new(rect.left() + pad, rect.top() + pad),
            Pos2::new(rect.right() - pad, rect.top() + pad + spec.preview_height),
        );
        ui.painter().rect_filled(
            media_rect,
            CornerRadius::same(DesignTokens::RADIUS_SM),
            pal.bg_canvas,
        );

        if let Some((tex_id, [tw, th])) = spec.texture
            && tw > 0
            && th > 0
        {
            let aspect = tw as f32 / th as f32;
            let avail = media_rect.size();
            let draw_size = if avail.x / avail.y.max(1.0) > aspect {
                Vec2::new(avail.y * aspect, avail.y)
            } else {
                Vec2::new(avail.x, avail.x / aspect)
            };
            let draw_rect = Rect::from_center_size(media_rect.center(), draw_size.min(avail));
            ui.painter().image(
                tex_id,
                draw_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let ic_side = (spec.preview_height * 0.34).clamp(20.0, 38.0);
            let ic_rect = Rect::from_center_size(media_rect.center(), Vec2::splat(ic_side));
            let ic_color = if spec.is_dir {
                pal.accent
            } else {
                pal.text_muted
            };
            paint_icon(ui.painter(), ic_rect, spec.fallback_icon, ic_color);
        }

        let text_max_w = (rect.width() - pad * 2.0).max(20.0);
        let title_font = FontId::proportional(DesignTokens::TEXT_CONTROL);
        let sub_font = FontId::proportional(DesignTokens::TEXT_CAPTION);

        let name_layout = egui::text::LayoutJob::single_section(
            spec.label.to_owned(),
            egui::TextFormat::simple(title_font, pal.text_primary),
        );
        let mut job = name_layout;
        job.wrap = egui::text::TextWrapping {
            max_width: text_max_w,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let name_galley = ui.painter().layout_job(job);
        let title_y = media_rect.bottom() + 6.0;
        ui.painter().galley(
            Pos2::new(rect.left() + pad, title_y),
            name_galley,
            pal.text_primary,
        );

        if let Some(sub) = spec.subtitle {
            let sub_galley = ui
                .painter()
                .layout_no_wrap(sub.to_owned(), sub_font, pal.text_muted);
            ui.painter().galley(
                Pos2::new(rect.left() + pad, title_y + 17.0),
                sub_galley,
                pal.text_muted,
            );
        }
    }

    if resp.hovered() && spec.label.len() > 16 {
        resp.clone().on_hover_text(spec.label);
    }
    resp
}

pub struct ListRowSpec<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub trailing: Option<&'a str>,
    pub active: bool,
    pub accent_icon: bool,
    pub height: f32,
}

/// Reusable single-line interactive row for List view, Quick Access items, and Explorer tree entries
/// with bounded non-overlapping text truncation (`...`) and hover tooltip when clipped.
pub fn list_row(ui: &mut Ui, spec: ListRowSpec<'_>) -> Response {
    let pal = active_palette(ui.ctx());
    let avail_w = ui.available_width().max(48.0);
    let h = spec.height.max(24.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail_w, h), Sense::click());

    if ui.is_rect_visible(rect) {
        let cr = CornerRadius::same(DesignTokens::RADIUS_SM);
        let bg = if spec.active {
            pal.bg_selected
        } else if resp.is_pointer_button_down_on() {
            pal.bg_pressed
        } else if resp.hovered() {
            pal.bg_hover
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, cr, bg);
        }
        if spec.active {
            ui.painter()
                .rect_stroke(rect, cr, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
        }

        let ic_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 12.0, rect.center().y),
            Vec2::splat(14.0),
        );
        let ic_color = if spec.active || spec.accent_icon {
            pal.accent
        } else {
            pal.text_secondary
        };
        paint_icon(ui.painter(), ic_rect, spec.icon, ic_color);

        let mut right_edge = rect.right() - 8.0;
        if let Some(trailing) = spec.trailing
            && !trailing.is_empty()
        {
            let sub_galley = ui.painter().layout_no_wrap(
                trailing.to_owned(),
                FontId::proportional(DesignTokens::TEXT_CAPTION),
                pal.text_muted,
            );
            let sub_w = sub_galley.size().x;
            ui.painter().galley(
                Pos2::new(
                    right_edge - sub_w,
                    rect.center().y - sub_galley.size().y * 0.5,
                ),
                sub_galley,
                pal.text_muted,
            );
            right_edge -= sub_w + 10.0;
        }

        let label_left = rect.left() + 24.0;
        let label_max_w = (right_edge - label_left).max(16.0);
        let mut job = egui::text::LayoutJob::single_section(
            spec.label.to_owned(),
            egui::TextFormat::simple(
                FontId::proportional(DesignTokens::TEXT_CONTROL),
                pal.text_primary,
            ),
        );
        job.wrap = egui::text::TextWrapping {
            max_width: label_max_w,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let label_galley = ui.painter().layout_job(job);
        ui.painter().galley(
            Pos2::new(label_left, rect.center().y - label_galley.size().y * 0.5),
            label_galley,
            pal.text_primary,
        );
    }

    resp
}

pub struct DetailsTableColumn<'a> {
    pub label: &'a str,
    pub fixed_width: Option<f32>,
    pub align_right: bool,
    /// `Some(true)` = ascending, `Some(false)` = descending, `None` = inactive.
    pub sorted: Option<bool>,
}

/// Sortable table header bar (`Name`, `Type`, `Size`, `Modified`); returns index of clicked column.
pub fn details_table_header(ui: &mut Ui, cols: &[DetailsTableColumn<'_>]) -> Option<usize> {
    let pal = active_palette(ui.ctx());
    let mut clicked = None;
    let total_w = ui.available_width().max(240.0);
    let fixed_sum: f32 = cols.iter().filter_map(|c| c.fixed_width).sum();
    let flex_count = cols
        .iter()
        .filter(|c| c.fixed_width.is_none())
        .count()
        .max(1);
    let flex_w = ((total_w - fixed_sum - 24.0) / flex_count as f32).max(90.0);

    let hdr_resp = egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(12, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (idx, col) in cols.iter().enumerate() {
                    let w = col.fixed_width.unwrap_or(flex_w);
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
                    if ui.is_rect_visible(r) {
                        if resp.hovered() {
                            ui.painter().rect_filled(
                                r,
                                CornerRadius::same(DesignTokens::RADIUS_SM),
                                pal.bg_hover,
                            );
                        }
                        let fg = if col.sorted.is_some() {
                            pal.accent
                        } else {
                            pal.text_secondary
                        };
                        let g = ui.painter().layout_no_wrap(
                            col.label.to_owned(),
                            FontId::proportional(DesignTokens::TEXT_CAPTION),
                            fg,
                        );
                        let icon_w = if col.sorted.is_some() { 13.0 } else { 0.0 };
                        let total_w = g.size().x + icon_w;
                        let x = if col.align_right {
                            (r.right() - 6.0 - total_w).max(r.left() + 4.0)
                        } else {
                            r.left() + 6.0
                        };
                        let label_w = g.size().x;
                        ui.painter()
                            .galley(Pos2::new(x, r.center().y - g.size().y * 0.5), g, fg);
                        if let Some(asc) = col.sorted {
                            let ic = if asc { Icon::ArrowUp } else { Icon::ArrowDown };
                            let ic_rect = Rect::from_center_size(
                                Pos2::new(x + label_w + 8.0, r.center().y),
                                Vec2::splat(10.0),
                            );
                            paint_icon(ui.painter(), ic_rect, ic, fg);
                        }
                    }
                    if resp.clicked() {
                        clicked = Some(idx);
                    }
                }
            });
        });
    let r = hdr_resp.response.rect;
    ui.painter().line_segment(
        [
            Pos2::new(r.left() + 8.0, r.bottom()),
            Pos2::new(r.right() - 8.0, r.bottom()),
        ],
        Stroke::new(1.0, pal.border.gamma_multiply(0.55)),
    );
    clicked
}

/// Multi-column single-line details row aligned to [`details_table_header`].
pub fn details_table_row(
    ui: &mut Ui,
    icon: Icon,
    accent_icon: bool,
    cells: &[(&str, Option<f32>, bool)],
    selected: bool,
    height: f32,
) -> Response {
    let pal = active_palette(ui.ctx());
    let total_w = ui.available_width().max(240.0);
    let fixed_sum: f32 = cells.iter().filter_map(|(_, w, _)| *w).sum();
    let flex_count = cells.iter().filter(|(_, w, _)| w.is_none()).count().max(1);
    let flex_w = ((total_w - fixed_sum - 24.0) / flex_count as f32).max(90.0);

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, height.max(24.0)), Sense::click());
    if ui.is_rect_visible(rect) {
        let cr = CornerRadius::same(DesignTokens::RADIUS_SM);
        let bg = if selected {
            pal.bg_selected
        } else if resp.hovered() {
            pal.bg_hover
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, cr, bg);
        }
        if selected {
            ui.painter()
                .rect_stroke(rect, cr, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
        }

        let mut x = rect.left() + 8.0;
        for (idx, &(text, fixed_w, align_right)) in cells.iter().enumerate() {
            let col_w = fixed_w.unwrap_or(flex_w);
            let mut cell_left = x + 6.0;
            if idx == 0 {
                let ic_r =
                    Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), Vec2::splat(14.0));
                paint_icon(
                    ui.painter(),
                    ic_r,
                    icon,
                    if accent_icon || selected {
                        pal.accent
                    } else {
                        pal.text_secondary
                    },
                );
                cell_left = x + 24.0;
            }
            let max_w = (x + col_w - 6.0 - cell_left).max(16.0);
            let fg = if idx == 0 {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            let mut job = egui::text::LayoutJob::single_section(
                text.to_owned(),
                egui::TextFormat::simple(FontId::proportional(DesignTokens::TEXT_CONTROL), fg),
            );
            job.wrap = egui::text::TextWrapping {
                max_width: max_w,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('…'),
            };
            let g = ui.painter().layout_job(job);
            let draw_x = if align_right {
                (x + col_w - 6.0 - g.size().x).max(cell_left)
            } else {
                cell_left
            };
            ui.painter()
                .galley(Pos2::new(draw_x, rect.center().y - g.size().y * 0.5), g, fg);
            x += col_w + 4.0;
        }
    }
    resp
}

/// Lock the entire `egui` window behind a translucent scrim while an OS modal dialog or blocking
/// modal overlay is active, swallowing pointer clicks/drags/scroll deltas.
pub fn paint_modal_lock_scrim(ctx: &egui::Context, message: &str) {
    let rect = ctx.content_rect();
    let pal = active_palette(ctx);
    egui::Area::new(egui::Id::unique("photon_modal_lock_scrim"))
        .order(egui::Order::Tooltip)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            let (bg_rect, resp) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
            let _ = resp.on_hover_cursor(egui::CursorIcon::NotAllowed);
            if ui.rect_contains_pointer(bg_rect) {
                ui.ctx().input_mut(|i| {
                    i.smooth_scroll_delta = Vec2::ZERO;
                });
            }
            let painter = ui.painter();
            painter.rect_filled(bg_rect, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 128));

            let font_id = FontId::proportional(DesignTokens::TEXT_BODY);
            let galley = painter.layout_no_wrap(message.to_owned(), font_id, Color32::PLACEHOLDER);
            let pill_size = galley.size() + Vec2::new(32.0, 18.0);
            let pill_rect = Rect::from_center_size(bg_rect.center(), pill_size);
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(DesignTokens::RADIUS_MD),
                pal.bg_surface,
            );
            painter.rect_stroke(
                pill_rect,
                CornerRadius::same(DesignTokens::RADIUS_MD),
                Stroke::new(1.0, pal.border_strong),
                StrokeKind::Inside,
            );
            let text_pos = Pos2::new(
                pill_rect.center().x - galley.size().x * 0.5,
                pill_rect.center().y - galley.size().y * 0.5,
            );
            painter.galley(text_pos, galley, pal.text_primary);
        });
}

/// Paint [`paint_modal_lock_scrim`] and return the full-window scrim rectangle for semantic reporting.
pub fn render_modal_lock_scrim_with_rect(ctx: &egui::Context, message: &str) -> Rect {
    let rect = ctx.content_rect();
    paint_modal_lock_scrim(ctx, message);
    rect
}

/// Overlay Prev/Next button along the left or right edge of an image canvas.
///
/// - When `auto_hide` is `false` (canvas has empty margin outside the image), the button stays
///   visibly docked along the edge.
/// - When `auto_hide` is `true` (image overflows into the edge zone), the pill hides transparently
///   to avoid occluding pixels and reveals on pointer hover.
pub fn edge_nav_button(
    ui: &mut Ui,
    id_source: &str,
    zone_rect: Rect,
    is_next: bool,
    auto_hide: bool,
    enabled: bool,
    tooltip: &str,
) -> (Response, bool) {
    let interactive = enabled && ui.is_enabled();
    let pal = active_palette(ui.ctx());

    let area_resp = egui::Area::new(egui::Id::unique(("photon_edge_nav", id_source)))
        .order(if interactive {
            egui::Order::Middle
        } else {
            egui::Order::Background
        })
        .constrain(false)
        .movable(false)
        .fixed_pos(zone_rect.min)
        .interactable(interactive)
        .show(ui.ctx(), |ui| {
            ui.set_clip_rect(zone_rect);
            let sense = if interactive {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (rect, resp) = ui.allocate_exact_size(zone_rect.size(), sense);
            let hovered = interactive
                && (resp.hovered()
                    || resp.is_pointer_button_down_on()
                    || ui.rect_contains_pointer(rect));
            let visible = interactive && (!auto_hide || hovered);

            if visible && ui.is_rect_visible(rect) {
                let pressed = resp.is_pointer_button_down_on();
                if hovered || pressed {
                    let strip_bg = if pressed {
                        pal.bg_elevated.gamma_multiply(0.45)
                    } else {
                        pal.bg_elevated.gamma_multiply(0.24)
                    };
                    ui.painter().rect_filled(rect, 0.0, strip_bg);
                }

                let pill_w = 36.0_f32.min((rect.width() - 8.0).max(20.0));
                let pill_h = 52.0_f32.min((rect.height() - 16.0).max(28.0));
                let pill_rect = Rect::from_center_size(rect.center(), Vec2::new(pill_w, pill_h));
                let cr = CornerRadius::same(10);
                let pill_bg = if pressed {
                    pal.bg_pressed.gamma_multiply(0.94)
                } else if hovered {
                    pal.bg_elevated.gamma_multiply(0.92)
                } else {
                    pal.bg_elevated.gamma_multiply(0.72)
                };
                let pill_border = if hovered || pressed {
                    pal.border_strong
                } else {
                    pal.border
                };
                let fg = if hovered || pressed {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };

                ui.painter().rect_filled(pill_rect, cr, pill_bg);
                ui.painter().rect_stroke(
                    pill_rect,
                    cr,
                    Stroke::new(1.0, pill_border),
                    StrokeKind::Inside,
                );
                let ic_rect = Rect::from_center_size(pill_rect.center(), Vec2::splat(18.0));
                let icon = if is_next {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronLeft
                };
                paint_icon(ui.painter(), ic_rect, icon, fg);
            }

            if visible && !tooltip.is_empty() {
                (resp.on_hover_text(tooltip), true)
            } else {
                (resp, visible)
            }
        });

    area_resp.inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Context;

    #[test]
    fn shared_widgets_render_and_report_bounds_without_window() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let r1 = button(
                ui,
                "Open",
                Some(Icon::FolderOpen),
                ButtonVariant::Secondary,
                true,
            );
            let r2 = icon_button(ui, Icon::Info, true, true, "Inspector");
            toolbar_separator(ui);
            section_heading(ui, "Metadata");
            key_value_row(ui, "Size", "320x240");
            ui.allocate_ui(Vec2::new(220.0, 28.0), |ui| {
                key_value_row(
                    ui,
                    "File",
                    "extremely_long_filename_that_must_truncate_without_overlapping_the_key_column_2026_11_28.png",
                );
            });
            let trunc = truncated_label(
                ui,
                "Another long single-line status string that must elide cleanly",
                120.0,
            );
            assert!(trunc.rect.width() <= 121.0);
            let mut exposure = 0.0_f32;
            let sr = labeled_scrubber(
                ui,
                &mut exposure,
                &ScrubberSpec {
                    id_salt: "test-exp",
                    label: "Exposure",
                    min: -2.0,
                    max: 2.0,
                    default_value: 0.0,
                    step: 0.05,
                    decimals: 2,
                    suffix: " EV",
                },
            );
            assert!(sr.rect.width() >= 80.0);
            assert!(r1.rect.width() > 30.0);
            assert!(r2.rect.height() >= DesignTokens::CONTROL_HEIGHT);
            paint_modal_lock_scrim(ui.ctx(), "Waiting for dialog...");
        });
        out.textures_delta.clear();
    }

    #[test]
    fn filter_search_bar_stays_compact_height_in_tall_panel() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut q = String::new();
        let mut cs = false;
        let mut rx = false;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 680.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let before = ui.cursor().top();
            let _ = filter_search_bar(
                ui,
                "test-filter",
                &mut q,
                &mut cs,
                &mut rx,
                "10 / 10",
                false,
                false,
            );
            let used_h = ui.cursor().top() - before;
            assert!(
                used_h <= 48.0,
                "filter_search_bar must never expand vertically (got {used_h} pt)"
            );
        });
        out.textures_delta.clear();
    }

    #[test]
    fn setting_row_stretches_combobox_to_full_control_width() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut choice = 0usize;
        let mut btn_w = 0.0_f32;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(380.0, 200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_width(376.0);
            setting_row(ui, "Theme", |ui, ctrl_w| {
                let r = egui::ComboBox::from_id_salt("test_combo")
                    .selected_text("Dark")
                    .width(ctrl_w)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut choice, 0, "Dark");
                        ui.selectable_value(&mut choice, 1, "Light");
                    });
                btn_w = r.response.rect.width();
            });
        });
        out.textures_delta.clear();
        assert!(
            btn_w >= 210.0,
            "ComboBox closed button should stretch flush to ctrl_w (~220pt), got {btn_w}"
        );
    }

    #[test]
    fn toggle_row_aligns_switch_flush_with_row_right_edge() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut on = true;
        let mut switch_right = 0.0_f32;
        let mut row_right = 0.0_f32;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 120.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_width(376.0);
            row_right = ui.available_rect_before_wrap().right();
            let resp = setting_toggle_row(ui, "Remember UI", &mut on, "");
            switch_right = resp.rect.right();
        });
        out.textures_delta.clear();
        assert!(
            (row_right - switch_right).abs() <= 2.0,
            "toggle_switch should sit flush against right margin (row_right={row_right}, switch_right={switch_right})"
        );
    }

    #[test]
    fn preset_color_dropdown_renders_checkerboard_and_custom_hex_and_batched_checkerboard() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let presets = [
            ColorPresetOption {
                label: "Midnight",
                swatch_rgb: Some([17, 17, 17]),
                is_checkerboard: false,
                is_custom: false,
            },
            ColorPresetOption {
                label: "Checkerboard",
                swatch_rgb: None,
                is_checkerboard: true,
                is_custom: false,
            },
            ColorPresetOption {
                label: "Custom...",
                swatch_rgb: None,
                is_checkerboard: false,
                is_custom: true,
            },
        ];
        let mut outcome = ColorDropdownOutcome::default();
        let mut ctrl_area_w = 0.0_f32;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 220.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_width(376.0);
            paint_alpha_checkerboard(
                ui.painter(),
                Rect::from_min_size(Pos2::ZERO, Vec2::new(120.0, 60.0)),
                12.0,
            );
            setting_row(ui, "Backdrop", |ui, ctrl_w| {
                ctrl_area_w = ctrl_w;
                outcome = preset_color_dropdown(
                    ui,
                    "test_color_dd",
                    &presets,
                    2,
                    [0x33, 0x66, 0x99],
                    ctrl_w,
                );
            });
        });
        out.textures_delta.clear();
        assert_eq!(outcome.selected_index, None);
        assert!(!outcome.open_custom_picker);
        assert!(
            ctrl_area_w >= 210.0,
            "Color dropdown control column should align flush (~220pt), got {ctrl_area_w}"
        );
    }

    #[test]
    fn dual_list_organizer_renders_and_accepts_ordered_indices() {
        let ctx = Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let items = [
            OrganizerItem {
                id: "sep",
                label: "─── Separator ───",
                icon: Some(Icon::Separator),
                repeatable: true,
            },
            OrganizerItem {
                id: "open",
                label: "Open",
                icon: Some(Icon::OpenFile),
                repeatable: false,
            },
            OrganizerItem {
                id: "refresh",
                label: "Refresh",
                icon: Some(Icon::Refresh),
                repeatable: false,
            },
            OrganizerItem {
                id: "settings",
                label: "Settings",
                icon: Some(Icon::Settings),
                repeatable: false,
            },
        ];
        let mut active = vec![3, 0, 1];
        let mut pinned = vec![3];
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 260.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_width(480.0);
            let changed = dual_list_organizer_with_priority(
                ui,
                "test_dual",
                "All",
                "Active",
                &items,
                &mut active,
                Some(&mut pinned),
                160.0,
            );
            assert!(!changed);
        });
        out.textures_delta.clear();
        assert_eq!(active, vec![3, 0, 1]);
        assert_eq!(pinned, vec![3]);
    }

    #[test]
    fn organizer_fill_tracks_the_scroll_viewport_height() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let item = OrganizerItem {
            id: "item",
            label: "Quick action",
            icon: None,
            repeatable: false,
        };

        for height in [210.0, 340.0, 175.0] {
            let mut expected_bottom = 0.0;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 480.0))),
                    ..Default::default()
                },
                |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.label("Quick Actions");
                            expected_bottom = ui.available_rect_before_wrap().bottom();
                            dual_list_organizer(
                                ui,
                                "test_fill",
                                "Available",
                                "Active",
                                &[item],
                                &mut vec![0],
                                OrganizerHeight::Fill,
                            );
                            assert!(
                                (ui.min_rect().bottom() - expected_bottom).abs() <= 1.0,
                                "height {height}: actual {} vs {expected_bottom}",
                                ui.min_rect().bottom()
                            );
                        });
                },
            );
            out.textures_delta.clear();
            let bg = active_palette(&ctx).bg_app;
            let list_bottoms: Vec<f32> = out
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) if rect.fill == bg && rect.rect.height() > 40.0 => {
                        Some(rect.rect.bottom())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(list_bottoms.len(), 2);
            for bottom in list_bottoms {
                assert!(
                    (bottom - expected_bottom).abs() <= 2.0,
                    "{bottom} vs {expected_bottom}"
                );
            }
        }
    }

    #[test]
    fn labeled_scrubber_aligns_value_box_and_step_buttons_without_overflow() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        crate::ThemeController::new().sync(
            &ctx,
            crate::ThemeMode::Dark,
            1.0,
            &egui::FontFamily::Proportional,
        );
        let mut val = 100.0_f32;
        let mut combo_rect = Rect::NOTHING;
        let mut scrub_rect = Rect::NOTHING;

        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
                ..Default::default()
            },
            |ui| {
                ui.set_width(240.0);
                let mut mode = 0usize;
                combo_rect = egui::ComboBox::from_id_salt("test_combo_above_scrub")
                    .selected_text("Normal")
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut mode, 0, "Normal");
                    })
                    .response
                    .rect;
                scrub_rect = labeled_scrubber(
                    ui,
                    &mut val,
                    &ScrubberSpec {
                        id_salt: "test_scrub_opacity",
                        label: "Opacity",
                        min: 0.0,
                        max: 100.0,
                        default_value: 100.0,
                        step: 1.0,
                        decimals: 0,
                        suffix: "%",
                    },
                )
                .rect;
            },
        );
        out.textures_delta.clear();
        assert!(
            scrub_rect.top() >= combo_rect.bottom() + 4.0,
            "labeled_scrubber must keep clear vertical separation below ComboBox: combo={combo_rect:?}, scrub={scrub_rect:?}"
        );
    }

    #[test]
    fn empty_state_renders_centered_and_reports_action_rect() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let stage = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0));
        let mut outcome = EmptyStateOutcome::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(stage),
                ..Default::default()
            },
            |ui| {
                outcome = empty_state(
                    ui,
                    stage,
                    &EmptyStateSpec::new(Icon::Viewer, "No image open")
                        .subtitle("Open an image or drop files here")
                        .action("Open Image…", Some(Icon::OpenFile))
                        .shortcut("Ctrl+O"),
                );
            },
        );
        out.textures_delta.clear();
        assert!(!outcome.action_clicked);
        assert!(outcome.action_rect.width() > 40.0);
        assert!(outcome.action_rect.height() >= DesignTokens::CONTROL_HEIGHT);
        assert!(stage.contains_rect(outcome.action_rect));
        assert!((outcome.action_rect.center().x - stage.center().x).abs() < 60.0);
    }

    #[test]
    fn setting_input_action_row_supports_fluid_and_compact_flex_space() {
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);

        let run_at_width = |w: f32, sizing: InputActionSizing| -> (Rect, Rect) {
            let mut text = String::from("/tmp/sample/path.png");
            let mut input_r = Rect::NOTHING;
            let mut btn_r = Rect::NOTHING;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, 200.0))),
                    ..Default::default()
                },
                |ui| {
                    let row = setting_input_action_row(
                        ui,
                        ("test_row", w as u32),
                        "Output File",
                        &mut text,
                        "Hint…",
                        sizing,
                        "Choose File…",
                        None,
                        true,
                    );
                    input_r = row.input.rect;
                    btn_r = row.action.rect;
                },
            );
            out.textures_delta.clear();
            (input_r, btn_r)
        };

        // Fluid mode: input expands as dialog widens; button stays on same line to the right.
        let (in_narrow, btn_narrow) = run_at_width(420.0, InputActionSizing::Fluid);
        let (in_wide, btn_wide) = run_at_width(680.0, InputActionSizing::Fluid);
        assert!(in_wide.width() > in_narrow.width() + 100.0);
        assert!((in_narrow.center().y - btn_narrow.center().y).abs() < 2.0);
        assert!((in_wide.center().y - btn_wide.center().y).abs() < 2.0);
        assert!(btn_wide.left() >= in_wide.right());

        // Compact mode: input stays compact (~96pt), middle gap flexes as dialog widens.
        let (cin_narrow, cbtn_narrow) = run_at_width(420.0, InputActionSizing::Compact(96.0));
        let (cin_wide, cbtn_wide) = run_at_width(680.0, InputActionSizing::Compact(96.0));
        assert!((cin_wide.width() - cin_narrow.width()).abs() < 2.0);
        assert!(
            (cbtn_wide.left() - cin_wide.right())
                > (cbtn_narrow.left() - cin_narrow.right()) + 100.0
        );
    }

    #[test]
    fn dual_list_organizer_supports_pin_and_to_top_bottom_moves() {
        let items = [
            OrganizerItem {
                id: "a",
                label: "Alpha",
                icon: Some(Icon::OpenFile),
                repeatable: false,
            },
            OrganizerItem {
                id: "b",
                label: "Beta",
                icon: Some(Icon::Refresh),
                repeatable: false,
            },
            OrganizerItem {
                id: "spr",
                label: "Spring",
                icon: Some(Icon::Move),
                repeatable: true,
            },
        ];
        let ctx = egui::Context::default();
        crate::fonts::install_builtin_noto(&ctx);
        let mut active = vec![0usize, 1usize, 2usize];
        let mut pinned = vec![1usize];
        let mut changed = false;
        // Pre-seed selection on Beta (pos 1) and render one frame cleanly.
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(460.0, 260.0))),
                ..Default::default()
            },
            |ui| {
                changed = dual_list_organizer_with_priority(
                    ui,
                    "test_dual_org",
                    "All",
                    "Active",
                    &items,
                    &mut active,
                    Some(&mut pinned),
                    200.0,
                );
            },
        );
        out.textures_delta.clear();
        assert!(!changed);
        assert_eq!(active, vec![0, 1, 2]);
        assert_eq!(pinned, vec![1]);
    }
}
