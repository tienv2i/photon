//! Declarative plugin UI primitives shared by every Photon application that hosts
//! out-of-process plugins (`comp-egui-kit`, L2 — no `fw-*`/L3 dependency).
//!
//! The widgets here are pure renderers: they take already-decoded manifest data and
//! parameter values, draw them with the shared Studio design tokens, and return the
//! edits as plain Rust values. All plugin process/registry logic stays in the host.

use std::collections::BTreeMap;

use egui::{
    Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, Pos2, Rect, RichText, Sense,
    Stroke, TextEdit, Ui, Vec2, Window,
};

use crate::dialogs::{
    DialogAction, DialogFooterSpec, OwnedPopupMenuEntry, OwnedPopupMenuItem, PopupMenuOptions,
    dialog_footer, owned_popup_menu_with_options,
};
use crate::format_bytes;
use crate::icons::{Icon, paint_icon};
use crate::sidebar::sidebar_spring;
use crate::theme::{DesignTokens, active_palette};
use crate::widgets::{
    ButtonVariant, InlineNoticeTone, SegmentOption, button, inline_notice_banner, key_value_row,
    section_heading, segmented_control_sized, setting_row, setting_toggle_row, toggle_switch,
    toolbar_icon_button, truncated_label,
};

// ---------------------------------------------------------------------------
// Value model (mirrors `fw-protocol::plugin::PluginParamKind` without depending on it)
// ---------------------------------------------------------------------------

/// Parameter kind rendered by [`param_control`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginParamKind {
    Bool,
    Int,
    Float,
    Enum,
    Color,
    Text,
    Path,
    Language,
}

impl PluginParamKind {
    /// Map the protocol's snake_case kind (`bool`, `int`, `language`, ...) to the
    /// renderer kind. Unknown kinds fall back to [`PluginParamKind::Text`].
    pub fn from_protocol(kind: &str) -> Self {
        match kind {
            "bool" => Self::Bool,
            "int" => Self::Int,
            "float" => Self::Float,
            "enum" => Self::Enum,
            "color" => Self::Color,
            "path" => Self::Path,
            "language" => Self::Language,
            _ => Self::Text,
        }
    }
}

/// Declarative condition checked against sibling parameter values in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginParamRule {
    pub key: String,
    pub equals: Option<String>,
    pub not_equals: Option<String>,
    pub one_of: Vec<String>,
}

impl PluginParamRule {
    /// Evaluate this rule against serialized parameter string values.
    pub fn matches(&self, values: &BTreeMap<String, String>) -> bool {
        let actual = values.get(&self.key).map(String::as_str).unwrap_or("");
        if let Some(expected) = &self.equals
            && actual != expected
        {
            return false;
        }
        if let Some(forbidden) = &self.not_equals
            && actual == forbidden
        {
            return false;
        }
        self.one_of.is_empty() || self.one_of.iter().any(|v| v == actual)
    }
}

/// One declarative parameter row.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginParamField {
    pub key: String,
    pub label: String,
    pub kind: PluginParamKind,
    pub options: Vec<String>,
    /// Optional human-readable display labels keyed by raw option value.
    pub option_labels: BTreeMap<String, String>,
    /// Current draft value as a string (`"true"`, `"2"`, `"vi"`, `"#RRGGBB"`).
    pub value: String,
    /// Manifest default serialized as a string (used by `Restore Default`).
    pub default_value: String,
    /// Whether this parameter row is interactive (`enabled_when`).
    pub enabled: bool,
    /// Whether this parameter row is rendered (`visible_when`).
    pub visible: bool,
    /// Optional rule re-evaluated dynamically in Settings (`enabled_when`).
    pub enabled_rule: Option<PluginParamRule>,
    /// Optional rule re-evaluated dynamically in Settings (`visible_when`).
    pub visible_rule: Option<PluginParamRule>,
    /// Whether this parameter should appear in the Settings modal's `Options` tab.
    pub show_in_settings: bool,
    /// Optional sibling parameter key to swap with via an inline swap button.
    pub swap_with: Option<String>,
    /// Whether the inline swap button is enabled when `swap_with` is present.
    pub swap_enabled: bool,
}

impl PluginParamField {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        kind: PluginParamKind,
        value: impl Into<String>,
    ) -> Self {
        let value = value.into();
        Self {
            key: key.into(),
            label: label.into(),
            kind,
            options: Vec::new(),
            option_labels: BTreeMap::new(),
            default_value: value.clone(),
            value,
            enabled: true,
            visible: true,
            enabled_rule: None,
            visible_rule: None,
            show_in_settings: true,
            swap_with: None,
            swap_enabled: true,
        }
    }

    pub fn with_default(mut self, default_value: impl Into<String>) -> Self {
        self.default_value = default_value.into();
        self
    }

    pub fn with_options<I, S>(mut self, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.options = options.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_option_labels(mut self, option_labels: BTreeMap<String, String>) -> Self {
        self.option_labels = option_labels;
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    pub fn with_enabled_rule(mut self, rule: Option<PluginParamRule>) -> Self {
        self.enabled_rule = rule;
        self
    }

    pub fn with_visible_rule(mut self, rule: Option<PluginParamRule>) -> Self {
        self.visible_rule = rule;
        self
    }

    pub fn with_show_in_settings(mut self, show: bool) -> Self {
        self.show_in_settings = show;
        self
    }

    pub fn with_swap_with(mut self, swap_with: Option<String>, swap_enabled: bool) -> Self {
        self.swap_with = swap_with;
        self.swap_enabled = swap_enabled;
        self
    }

    /// Value as a JSON scalar matching the parameter kind.
    pub fn json_value(&self) -> serde_json::Value {
        match self.kind {
            PluginParamKind::Bool => serde_json::Value::Bool(self.value == "true"),
            PluginParamKind::Int => self
                .value
                .trim()
                .parse::<i64>()
                .map(serde_json::Value::from)
                .unwrap_or_else(|_| serde_json::Value::from(0)),
            PluginParamKind::Float => self
                .value
                .trim()
                .parse::<f64>()
                .map(|v| serde_json::Value::from(v as f32))
                .unwrap_or_else(|_| serde_json::Value::from(0.0_f32)),
            _ => serde_json::Value::String(self.value.clone()),
        }
    }
}

/// Re-evaluate `enabled` and `visible` on `fields` from their `enabled_rule` / `visible_rule`.
pub fn refresh_param_field_conditions(fields: &mut [PluginParamField]) {
    let values: BTreeMap<String, String> = fields
        .iter()
        .map(|f| (f.key.clone(), f.value.clone()))
        .collect();
    for field in fields.iter_mut() {
        if !field.show_in_settings {
            field.visible = false;
        } else if let Some(rule) = &field.visible_rule {
            field.visible = rule.matches(&values);
        } else {
            field.visible = true;
        }
        if let Some(rule) = &field.enabled_rule {
            field.enabled = rule.matches(&values);
        }
    }
}

/// Stable identifier for one parameter control (`plugin-param-<key>`).
pub fn param_widget_id(plugin_id: &str, key: &str) -> Id {
    Id::unique(("plugin-param", plugin_id, key))
}

/// Render one parameter row. Returns `true` when the draft value changed.
pub fn param_control(ui: &mut Ui, plugin_id: &str, field: &mut PluginParamField) -> bool {
    param_control_with_swap(ui, plugin_id, field).0
}

fn param_control_with_swap(
    ui: &mut Ui,
    plugin_id: &str,
    field: &mut PluginParamField,
) -> (bool, bool) {
    if !field.visible {
        return (false, false);
    }
    let id = param_widget_id(plugin_id, &field.key);
    ui.add_enabled_ui(field.enabled, |ui| {
        ui.push_id(id, |ui| match field.kind {
            PluginParamKind::Bool => {
                let mut checked = field.value == "true";
                setting_toggle_row(ui, &field.label, &mut checked, "");
                let changed = checked != (field.value == "true");
                if changed {
                    field.value = if checked { "true" } else { "false" }.to_owned();
                }
                (changed, false)
            }
            PluginParamKind::Enum | PluginParamKind::Language => render_choice_row(ui, field),
            PluginParamKind::Color => {
                let mut changed = false;
                let mut rgb = parse_hex_color_rgb(&field.value).unwrap_or([255, 255, 255]);
                setting_row(ui, &field.label, |ui, width| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            field.value = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                            changed = true;
                        }
                        let edit_w =
                            (width - ui.spacing().interact_size.x - DesignTokens::SPACE_XS)
                                .max(64.0);
                        let mut text = field.value.clone();
                        let resp = ui.add_sized(
                            Vec2::new(edit_w, DesignTokens::CONTROL_HEIGHT),
                            TextEdit::singleline(&mut text),
                        );
                        if resp.changed() {
                            field.value = text;
                            changed = true;
                        }
                    });
                });
                (changed, false)
            }
            PluginParamKind::Int
            | PluginParamKind::Float
            | PluginParamKind::Text
            | PluginParamKind::Path => {
                let mut changed = false;
                setting_row(ui, &field.label, |ui, width| {
                    let mut text = field.value.clone();
                    let resp = ui.add_sized(
                        Vec2::new(width, DesignTokens::CONTROL_HEIGHT),
                        TextEdit::singleline(&mut text),
                    );
                    if resp.changed() {
                        field.value = text;
                        changed = true;
                    }
                });
                (changed, false)
            }
        })
        .inner
    })
    .inner
}

fn parse_hex_color_rgb(raw: &str) -> Option<[u8; 3]> {
    let hex = raw.trim().trim_start_matches('#');
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some([r, g, b])
    } else if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
        Some([r * 17, g * 17, b * 17])
    } else {
        None
    }
}

fn display_option_label<'a>(labels: &'a BTreeMap<String, String>, option: &'a str) -> &'a str {
    labels.get(option).map(String::as_str).unwrap_or(option)
}

fn render_choice_row(ui: &mut Ui, field: &mut PluginParamField) -> (bool, bool) {
    let mut changed = false;
    let mut swap_clicked = false;
    let row_label = field.label.clone();
    let options = field.options.clone();
    let option_labels = field.option_labels.clone();
    let current = options
        .iter()
        .position(|option| *option == field.value)
        .unwrap_or(0);
    let selected_text = display_option_label(&option_labels, &field.value).to_owned();
    let has_swap = field.swap_with.is_some();
    let swap_enabled = field.enabled && field.swap_enabled;
    setting_row(ui, &row_label, |ui, width| {
        let gap = DesignTokens::SPACE_XS;
        let swap_side = DesignTokens::CONTROL_HEIGHT;
        let combo_w = if has_swap {
            (width - swap_side - gap).max(72.0)
        } else {
            width
        };
        let long_label = options
            .iter()
            .any(|o| display_option_label(&option_labels, o).chars().count() > 12);
        if !has_swap && options.len() <= 3 && !options.is_empty() && !long_label {
            let segments: Vec<SegmentOption<'_>> = options
                .iter()
                .map(|option| SegmentOption {
                    id: option.as_str(),
                    label: display_option_label(&option_labels, option),
                    icon: None,
                    tooltip: "",
                })
                .collect();
            let outcome = segmented_control_sized(
                ui,
                &segments,
                current,
                width,
                DesignTokens::CONTROL_HEIGHT,
            );
            if let Some(index) = outcome.clicked_index
                && let Some(option) = options.get(index)
            {
                field.value = option.clone();
                changed = true;
            }
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if ui.layer_id().order == Order::Tooltip {
                    let pal = active_palette(ui.ctx());
                    let open_id = Id::unique(("photon_plugin_choice_open", &field.key));
                    let mut popup_open = ui
                        .ctx()
                        .data(|d| d.get_temp::<bool>(open_id))
                        .unwrap_or(false);
                    let (btn_rect, btn_resp) = ui.allocate_exact_size(
                        Vec2::new(combo_w, DesignTokens::CONTROL_HEIGHT),
                        Sense::click(),
                    );
                    let bg = if popup_open || btn_resp.hovered() {
                        pal.bg_elevated
                    } else {
                        pal.bg_surface
                    };
                    let stroke_col = if popup_open || btn_resp.has_focus() {
                        pal.accent
                    } else {
                        pal.border_strong
                    };
                    ui.painter().rect(
                        btn_rect,
                        CornerRadius::same(DesignTokens::RADIUS_SM),
                        bg,
                        Stroke::new(1.0, stroke_col),
                        egui::StrokeKind::Inside,
                    );
                    let text_rect = Rect::from_min_max(
                        Pos2::new(btn_rect.left() + 8.0, btn_rect.top()),
                        Pos2::new(
                            (btn_rect.right() - 22.0).max(btn_rect.left() + 20.0),
                            btn_rect.bottom(),
                        ),
                    );
                    let mut text_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(text_rect)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    truncated_label(
                        &mut text_ui,
                        RichText::new(selected_text.as_str()).color(pal.text_primary),
                        text_rect.width(),
                    );
                    let chevron_rect = Rect::from_center_size(
                        Pos2::new(btn_rect.right() - 12.0, btn_rect.center().y),
                        Vec2::splat(12.0),
                    );
                    paint_icon(
                        ui.painter(),
                        chevron_rect,
                        Icon::ChevronDown,
                        pal.text_secondary,
                    );

                    if btn_resp.clicked() {
                        popup_open = !popup_open;
                    }
                    if popup_open {
                        let any_id = Id::unique("photon_plugin_choice_any_open");
                        ui.ctx().data_mut(|d| d.insert_temp(any_id, true));
                        let entries: Vec<OwnedPopupMenuEntry> = options
                            .iter()
                            .map(|opt| {
                                let lbl = display_option_label(&option_labels, opt).to_owned();
                                OwnedPopupMenuEntry::Item(OwnedPopupMenuItem {
                                    id: opt.clone(),
                                    label: lbl,
                                    shortcut: String::new(),
                                    icon: None,
                                    enabled: true,
                                    danger: false,
                                    active: *opt == field.value,
                                })
                            })
                            .collect();
                        let menu_out = owned_popup_menu_with_options(
                            ui.ctx(),
                            &format!("photon_plugin_choice_menu_{}", field.key),
                            Pos2::new(btn_rect.left(), btn_rect.bottom() + 2.0),
                            &entries,
                            &mut popup_open,
                            PopupMenuOptions {
                                stay_open_ids: &[],
                                trigger_rect: Some(btn_rect),
                                trailing_check: true,
                            },
                        );
                        if let Some(clicked_opt) = menu_out.clicked_id
                            && clicked_opt != field.value
                        {
                            field.value = clicked_opt;
                            changed = true;
                        }
                    }
                    ui.ctx().data_mut(|d| d.insert_temp(open_id, popup_open));
                } else {
                    egui::ComboBox::from_id_salt(("plugin-choice", &field.key))
                        .selected_text(selected_text.as_str())
                        .width(combo_w)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for option in &options {
                                let selected = *option == field.value;
                                let lbl = display_option_label(&option_labels, option);
                                if ui.selectable_label(selected, lbl).clicked() && !selected {
                                    field.value = option.clone();
                                    changed = true;
                                }
                            }
                        });
                }
                if has_swap {
                    let swap_r = toolbar_icon_button(
                        ui,
                        Icon::SwapColors,
                        false,
                        swap_enabled,
                        "Swap values",
                        swap_side,
                    );
                    if swap_r.clicked() && swap_enabled {
                        swap_clicked = true;
                    }
                }
            });
        }
    });
    (changed, swap_clicked)
}

// ---------------------------------------------------------------------------
// Catalog row
// ---------------------------------------------------------------------------

/// Availability of a catalog entry, rendered as a status badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginAvailabilityBadge {
    Available,
    Incompatible,
}

/// One row of the plugin catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginCatalogEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub detail: String,
    pub availability: PluginAvailabilityBadge,
}

/// Outcome of [`plugin_catalog_row`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PluginCatalogRowOutcome {
    pub selected: bool,
    pub run_clicked: bool,
}

/// Render a selectable catalog row with a compatibility badge and a `Run` button.
pub fn plugin_catalog_row(
    ui: &mut Ui,
    entry: &PluginCatalogEntry,
    selected: bool,
    run_label: &str,
) -> PluginCatalogRowOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = PluginCatalogRowOutcome::default();
    let row_w = ui.available_width();
    let height = DesignTokens::CONTROL_HEIGHT + 8.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, height), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter()
                .rect_filled(rect, DesignTokens::RADIUS_SM, pal.bg_elevated);
        }
        let mut text_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(8.0, 4.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        text_ui.vertical(|ui| {
            crate::widgets::truncated_label(
                ui,
                RichText::new(&entry.name).color(pal.text_primary).strong(),
                ui.available_width(),
            );
            let detail_color = match entry.availability {
                PluginAvailabilityBadge::Available => pal.text_muted,
                PluginAvailabilityBadge::Incompatible => pal.danger,
            };
            crate::widgets::truncated_label(
                ui,
                RichText::new(format!(
                    "{} · v{} · {}",
                    entry.id, entry.version, entry.detail
                ))
                .size(DesignTokens::TEXT_CAPTION)
                .color(detail_color),
                ui.available_width(),
            );
        });
    }
    outcome.selected = resp.clicked();
    let availability = entry.availability;
    ui.allocate_ui_with_layout(
        Vec2::new(row_w, DesignTokens::CONTROL_HEIGHT),
        Layout::right_to_left(Align::Center),
        |ui| {
            let enabled = availability == PluginAvailabilityBadge::Available;
            if button(ui, run_label, None, ButtonVariant::Primary, enabled).clicked() {
                outcome.run_clicked = true;
            }
            let (badge_text, badge_color) = match availability {
                PluginAvailabilityBadge::Available => ("Compatible", pal.text_muted),
                PluginAvailabilityBadge::Incompatible => ("Missing capabilities", pal.danger),
            };
            ui.label(
                RichText::new(badge_text)
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(badge_color),
            );
        },
    );
    outcome
}

// ---------------------------------------------------------------------------
// Job progress
// ---------------------------------------------------------------------------

/// Progress snapshot for a running plugin job.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginJobProgress {
    pub stage: String,
    pub message: String,
    /// `0.0..=100.0`, or `None` for an indeterminate stage (model load, warm-up).
    pub percent: Option<f32>,
}

/// Outcome of [`plugin_job_progress_row`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PluginJobProgressOutcome {
    pub cancel_clicked: bool,
}

/// Render a job progress row with stage text, an optionable bar, and `Cancel`.
pub fn plugin_job_progress_row(
    ui: &mut Ui,
    progress: &PluginJobProgress,
    cancel_enabled: bool,
) -> PluginJobProgressOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = PluginJobProgressOutcome::default();
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(width, DesignTokens::CONTROL_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.label(
                RichText::new(&progress.stage)
                    .color(pal.text_secondary)
                    .size(DesignTokens::TEXT_CAPTION),
            );
            ui.label(
                RichText::new(&progress.message)
                    .color(pal.text_muted)
                    .size(DesignTokens::TEXT_CAPTION),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Cancel", None, ButtonVariant::Secondary, cancel_enabled).clicked() {
                    outcome.cancel_clicked = true;
                }
            });
        },
    );
    match progress.percent {
        Some(percent) => {
            let fraction = (percent / 100.0).clamp(0.0, 1.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), egui::Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().rect_filled(rect, 2.0, pal.bg_canvas);
                let filled = egui::Rect::from_min_size(
                    rect.min,
                    Vec2::new(rect.width() * fraction, rect.height()),
                );
                ui.painter().rect_filled(filled, 2.0, pal.accent);
            }
        }
        None => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(DesignTokens::TEXT_CAPTION));
                if progress.stage.trim().is_empty() && progress.message.trim().is_empty() {
                    ui.label(
                        RichText::new("Working…")
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }
            });
        }
    }
    ui.add_space(4.0);
    outcome
}

// ---------------------------------------------------------------------------
// Result card
// ---------------------------------------------------------------------------

/// One rendered result row (OCR block or translation segment).
#[derive(Debug, Clone, PartialEq)]
pub struct PluginResultLine {
    pub text: String,
    pub detail: String,
    pub error: bool,
}

/// Outcome of [`plugin_result_card`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PluginResultCardOutcome {
    pub show_clicked: bool,
    pub retry_clicked: bool,
    pub copy_clicked: bool,
    pub clear_clicked: bool,
}

/// Render a result card listing OCR/translation lines plus `Show/Retry/Copy/Clear`.
pub fn plugin_result_card(
    ui: &mut Ui,
    title: &str,
    lines: &[PluginResultLine],
    actions_enabled: bool,
) -> PluginResultCardOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = PluginResultCardOutcome::default();
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(width, DesignTokens::CONTROL_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.label(RichText::new(title).strong().color(pal.text_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Clear", None, ButtonVariant::Ghost, actions_enabled).clicked() {
                    outcome.clear_clicked = true;
                }
                if button(ui, "Copy", None, ButtonVariant::Ghost, actions_enabled).clicked() {
                    outcome.copy_clicked = true;
                }
                if button(ui, "Retry", None, ButtonVariant::Ghost, actions_enabled).clicked() {
                    outcome.retry_clicked = true;
                }
                if button(ui, "Show", None, ButtonVariant::Ghost, actions_enabled).clicked() {
                    outcome.show_clicked = true;
                }
            });
        },
    );
    if lines.is_empty() {
        ui.label(
            RichText::new("No results yet")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return outcome;
    }
    egui::ScrollArea::vertical()
        .id_salt(("plugin_result_card_lines", title))
        .max_height(260.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for line in lines {
                let color = if line.error {
                    pal.danger
                } else {
                    pal.text_primary
                };
                ui.label(RichText::new(&line.text).color(color));
                if !line.detail.is_empty() {
                    ui.label(
                        RichText::new(&line.detail)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }
            }
        });
    outcome
}

// ---------------------------------------------------------------------------
// Unified Settings `Plugins` tab & per-plugin modal (`Order::Tooltip`)
// ---------------------------------------------------------------------------

/// Current transfer state for an AI model declared by a plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PluginModelDownloadState {
    #[default]
    Idle,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Failed(String),
}

/// Pure UI view model for one downloadable AI model row inside Per-Plugin Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginModelUiItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size_bytes: u64,
    pub url: String,
    pub installed: bool,
    pub bytes_on_disk: u64,
    pub download_state: PluginModelDownloadState,
}

/// Pure UI view model for one discovered plugin inside the Settings `Plugins` tab.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginManagementEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub hooks_label: String,
    pub runtime_label: String,
    pub availability: PluginAvailabilityBadge,
    pub availability_detail: String,
    pub enabled: bool,
    pub removable: bool,
    pub install_path: String,
    pub models: Vec<PluginModelUiItem>,
    pub params: Vec<PluginParamField>,
    pub python_bin_override: Option<String>,
    pub python_packages: Vec<(String, bool)>,
}

/// Live log view model for Python venv / pip install operations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPythonTaskLogUi {
    pub active: bool,
    pub title: String,
    pub lines: Vec<String>,
    pub finished_ok: Option<bool>,
    pub summary: String,
}

impl PluginPythonTaskLogUi {
    pub fn should_show(&self) -> bool {
        self.active || !self.lines.is_empty() || !self.summary.trim().is_empty()
    }
}

/// View model for the shared global Python environment card inside `Settings -> Plugins`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPythonEnvUi {
    pub effective_python: String,
    pub configured_python: Option<String>,
    pub shared_venv_exists: bool,
    pub shared_venv_path: String,
    pub busy: bool,
    pub task_log: Option<PluginPythonTaskLogUi>,
}

/// Action emitted by [`render_python_task_log_panel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PythonTaskLogAction {
    None,
    Dismiss,
    Cancel,
}

/// Render a compact live terminal log box for venv / package installation.
pub fn render_python_task_log_panel(
    ui: &mut Ui,
    log: &PluginPythonTaskLogUi,
) -> PythonTaskLogAction {
    let pal = active_palette(ui.ctx());
    let mut action = PythonTaskLogAction::None;
    let stroke_col = match log.finished_ok {
        Some(true) => pal.accent,
        Some(false) => pal.danger,
        None => pal.border_strong,
    };
    Frame::NONE
        .fill(pal.bg_canvas)
        .stroke(Stroke::new(1.0, stroke_col))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let status_col = match log.finished_ok {
                    Some(true) => pal.accent,
                    Some(false) => pal.danger,
                    None => pal.text_primary,
                };
                ui.label(
                    RichText::new(if log.title.trim().is_empty() {
                        "Python Task"
                    } else {
                        log.title.as_str()
                    })
                    .size(DesignTokens::TEXT_CAPTION)
                    .strong()
                    .color(status_col),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if log.active {
                        if button(ui, "Cancel", None, ButtonVariant::Secondary, true).clicked() {
                            action = PythonTaskLogAction::Cancel;
                        }
                    } else if button(ui, "Dismiss", None, ButtonVariant::Ghost, true).clicked() {
                        action = PythonTaskLogAction::Dismiss;
                    }
                    if !log.summary.trim().is_empty() {
                        truncated_label(
                            ui,
                            RichText::new(&log.summary)
                                .size(DesignTokens::TEXT_CAPTION)
                                .color(status_col),
                            (ui.available_width() - 8.0).max(60.0),
                        );
                    }
                });
            });
            ui.add_space(4.0);
            let log_height_id = Id::unique("photon_python_task_log_height");
            let mut log_height = ui
                .ctx()
                .data(|d| d.get_temp::<f32>(log_height_id))
                .unwrap_or(120.0)
                .clamp(80.0, 480.0);
            egui::ScrollArea::vertical()
                .id_salt(("photon_python_task_log_scroll", &log.title))
                .min_scrolled_height(log_height)
                .max_height(log_height)
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    if log.lines.is_empty() {
                        ui.label(
                            RichText::new("Waiting for output...")
                                .monospace()
                                .size(11.0)
                                .color(pal.text_muted),
                        );
                    } else {
                        for line in &log.lines {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line)
                                        .monospace()
                                        .size(11.0)
                                        .color(pal.text_secondary),
                                )
                                .wrap(),
                            );
                        }
                    }
                });
            // Bottom vertical resize grip so users can drag downward to expand the log box.
            let grip_w = ui.available_width().max(40.0);
            let (grip_rect, grip_resp) =
                ui.allocate_exact_size(Vec2::new(grip_w, 8.0), Sense::drag());
            let grip_resp = grip_resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
            let pill_col = if grip_resp.dragged() || grip_resp.hovered() {
                pal.text_secondary
            } else {
                pal.border_strong
            };
            let pill_rect = Rect::from_center_size(grip_rect.center(), Vec2::new(36.0, 2.0));
            ui.painter().rect_filled(pill_rect, 1.0, pill_col);
            if grip_resp.dragged() {
                let dy = grip_resp.drag_delta().y;
                if dy.abs() > 0.0 {
                    log_height = (log_height + dy).clamp(80.0, 480.0);
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(log_height_id, log_height));
                    ui.ctx().request_repaint();
                }
            }
        });
    action
}

/// Render the shared global Python environment card (`Shared AI Venv` + custom `Python Binary`)
/// above the Installed Plugins list in `Settings -> Plugins`.
pub fn plugins_python_env_section(
    ui: &mut Ui,
    env_ui: &PluginPythonEnvUi,
    out: &mut PluginsTabControllerOutcome,
) {
    let pal = active_palette(ui.ctx());
    let draft_id = Id::unique("photon_global_python_bin_draft");
    let mut draft = ui
        .ctx()
        .data(|d| d.get_temp::<String>(draft_id))
        .unwrap_or_else(|| env_ui.configured_python.clone().unwrap_or_default());

    let card = Frame::NONE
        .fill(pal.bg_elevated)
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(Margin::symmetric(10, 8));
    card.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            section_heading(ui, "Python Runtime");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let venv_label = if env_ui.busy {
                    "Working…"
                } else if env_ui.shared_venv_exists {
                    "Shared Venv Ready"
                } else {
                    "Create Shared Venv"
                };
                if button(
                    ui,
                    venv_label,
                    Some(Icon::Plus),
                    if env_ui.shared_venv_exists {
                        ButtonVariant::Secondary
                    } else {
                        ButtonVariant::Primary
                    },
                    !env_ui.busy,
                )
                .clicked()
                {
                    out.create_shared_venv_clicked = true;
                }
                if button(
                    ui,
                    "Browse…",
                    Some(Icon::FolderOpen),
                    ButtonVariant::Secondary,
                    true,
                )
                .clicked()
                {
                    out.browse_global_python_clicked = true;
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let input_w = (ui.available_width() - 130.0).max(120.0);
            let resp = ui.add_sized(
                Vec2::new(input_w, DesignTokens::CONTROL_HEIGHT),
                egui::TextEdit::singleline(&mut draft).hint_text("Auto (Shared Venv -> python3)"),
            );
            let current = env_ui.configured_python.as_deref().unwrap_or("");
            let dirty = draft.trim() != current.trim();
            if button(ui, "Save", None, ButtonVariant::Primary, dirty).clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && dirty)
            {
                let clean = draft.trim();
                out.save_global_python_bin = Some((!clean.is_empty()).then(|| clean.to_owned()));
            }
            if button(
                ui,
                "Auto",
                None,
                ButtonVariant::Secondary,
                env_ui.configured_python.is_some(),
            )
            .clicked()
            {
                draft.clear();
                out.save_global_python_bin = Some(None);
            }
        });
        ui.add_space(2.0);
        truncated_label(
            ui,
            RichText::new(format!("Active: {}", env_ui.effective_python))
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
            ui.available_width(),
        );
        if let Some(log) = &env_ui.task_log
            && log.should_show()
        {
            ui.add_space(6.0);
            match render_python_task_log_panel(ui, log) {
                PythonTaskLogAction::Dismiss => out.dismiss_python_log_clicked = true,
                PythonTaskLogAction::Cancel => out.cancel_python_task_clicked = true,
                PythonTaskLogAction::None => {}
            }
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft));
    ui.add_space(8.0);
}

/// Actions emitted by [`plugins_management_section`] in Settings Tab `Plugins`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginsTabOutcome {
    pub refresh_clicked: bool,
    pub install_clicked: bool,
    pub toggled_plugin: Option<(String, bool)>,
    pub remove_plugin: Option<String>,
    pub open_plugin_settings: Option<String>,
}

/// Render the shared `Plugins` tab body across Viewer, Manager, and Editor.
pub fn plugins_management_section(
    ui: &mut Ui,
    plugins: &[PluginManagementEntry],
    rejected_summary: Option<&str>,
    notice: Option<&str>,
    busy: bool,
) -> PluginsTabOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = PluginsTabOutcome::default();

    ui.horizontal(|ui| {
        section_heading(ui, "Installed Plugins");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if button(
                ui,
                "Install Plugin…",
                Some(Icon::Plus),
                ButtonVariant::Primary,
                !busy,
            )
            .clicked()
            {
                outcome.install_clicked = true;
            }
            if button(
                ui,
                "Refresh",
                Some(Icon::Refresh),
                ButtonVariant::Secondary,
                !busy,
            )
            .clicked()
            {
                outcome.refresh_clicked = true;
            }
        });
    });

    ui.add_space(4.0);
    if let Some(msg) = notice
        && !msg.trim().is_empty()
    {
        inline_notice_banner(ui, msg, InlineNoticeTone::Info);
        ui.add_space(4.0);
    }
    if let Some(rej) = rejected_summary
        && !rej.trim().is_empty()
    {
        inline_notice_banner(ui, rej, InlineNoticeTone::Danger);
        ui.add_space(4.0);
    }

    if plugins.is_empty() {
        inline_notice_banner(
            ui,
            "No plugins installed. Click Install Plugin… to add a plugin folder containing plugin.json.",
            InlineNoticeTone::Info,
        );
        return outcome;
    }

    for entry in plugins {
        let card = Frame::NONE
            .fill(pal.bg_elevated)
            .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(Margin::symmetric(10, 8));
        card.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let meta = format!(
                        "{} · v{} · {}",
                        entry.id, entry.version, entry.runtime_label
                    );
                    let title_w = (ui.available_width() - 188.0).max(110.0);
                    truncated_label(
                        ui,
                        RichText::new(&entry.name).strong().color(if entry.enabled {
                            pal.text_primary
                        } else {
                            pal.text_muted
                        }),
                        title_w,
                    );
                    truncated_label(
                        ui,
                        RichText::new(meta)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                        title_w,
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let mut en = entry.enabled;
                    let sw_resp = ui
                        .push_id(("plugin-enable-switch", &entry.id), |ui| {
                            toggle_switch(ui, &mut en)
                        })
                        .inner;
                    if sw_resp.changed() {
                        outcome.toggled_plugin = Some((entry.id.clone(), en));
                    }
                    if button(
                        ui,
                        "Remove",
                        None,
                        ButtonVariant::Secondary,
                        entry.removable && !busy,
                    )
                    .clicked()
                    {
                        outcome.remove_plugin = Some(entry.id.clone());
                    }
                    if button(
                        ui,
                        "Settings…",
                        Some(Icon::Settings),
                        ButtonVariant::Secondary,
                        !busy,
                    )
                    .clicked()
                    {
                        outcome.open_plugin_settings = Some(entry.id.clone());
                    }
                });
            });

            let sub = if !entry.description.trim().is_empty() {
                entry.description.as_str()
            } else if !entry.hooks_label.is_empty() {
                entry.hooks_label.as_str()
            } else {
                ""
            };
            if !sub.is_empty() {
                ui.add_space(2.0);
                truncated_label(
                    ui,
                    RichText::new(sub)
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_secondary),
                    ui.available_width(),
                );
            }
            if !entry.enabled {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Disabled")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                );
            } else if entry.availability == PluginAvailabilityBadge::Incompatible {
                ui.add_space(2.0);
                truncated_label(
                    ui,
                    RichText::new(&entry.availability_detail)
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.danger),
                    ui.available_width(),
                );
            } else if !entry.models.is_empty() {
                let installed_cnt = entry.models.iter().filter(|m| m.installed).count();
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format!(
                        "AI Models: {installed_cnt}/{} downloaded",
                        entry.models.len()
                    ))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
                );
            }
        });
        ui.add_space(6.0);
    }

    outcome
}

/// Actions emitted by [`plugin_settings_dialog`] (`Order::Tooltip` above Settings modal).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginSettingsModalOutcome {
    pub apply_clicked: bool,
    pub ok_clicked: bool,
    pub cancel_clicked: bool,
    pub restore_default_clicked: bool,
    pub download_model_id: Option<String>,
    pub cancel_download_model_id: Option<String>,
    pub delete_model_id: Option<String>,
    pub install_packages: Option<Vec<String>>,
    pub dismiss_python_log_clicked: bool,
    pub cancel_python_task_clicked: bool,
}

/// Level-2 blocking modal (`Order::Tooltip`) for per-plugin AI model downloads & options.
/// Uses a fixed `id_salt`, supports `Escape` close, and `Restore Default --- OK | Cancel | Apply`.
pub fn plugin_settings_dialog(
    ctx: &egui::Context,
    open: &mut bool,
    plugin: &PluginManagementEntry,
    draft_params: &mut [PluginParamField],
    draft_python_bin: &mut String,
    is_dirty: bool,
) -> PluginSettingsModalOutcome {
    plugin_settings_dialog_with_log(
        ctx,
        open,
        plugin,
        draft_params,
        draft_python_bin,
        None,
        is_dirty,
    )
}

/// Level-2 blocking modal (`Order::Tooltip`) with optional live Python install log panel.
pub fn plugin_settings_dialog_with_log(
    ctx: &egui::Context,
    open: &mut bool,
    plugin: &PluginManagementEntry,
    draft_params: &mut [PluginParamField],
    draft_python_bin: &mut String,
    task_log: Option<&PluginPythonTaskLogUi>,
    is_dirty: bool,
) -> PluginSettingsModalOutcome {
    let mut outcome = PluginSettingsModalOutcome::default();
    if !*open {
        return outcome;
    }

    let any_dropdown_id = Id::unique("photon_plugin_choice_any_open");
    let any_dropdown_open = ctx
        .data(|d| d.get_temp::<bool>(any_dropdown_id))
        .unwrap_or(false);
    ctx.data_mut(|d| d.insert_temp(any_dropdown_id, false));

    if !any_dropdown_open
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        *open = false;
        outcome.cancel_clicked = true;
        return outcome;
    }

    let viewport = ctx.content_rect();
    let bd_resp = egui::Area::new(Id::unique("photon_plugin_detail_backdrop"))
        .order(Order::Foreground)
        .fixed_pos(viewport.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(viewport.size());
            let (bg, _) = ui.allocate_exact_size(viewport.size(), Sense::click_and_drag());
            ui.painter()
                .rect_filled(bg, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 120));
        });
    ctx.move_to_top(bd_resp.response.layer_id);

    let pal = active_palette(ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::same(16))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_MD))
        .stroke(Stroke::new(1.0, pal.border_strong));

    let margin = 10.0_f32;
    let min_size = Vec2::new(320.0, 240.0);
    let max_size = Vec2::new(
        (viewport.width() - margin * 2.0).max(min_size.x),
        (viewport.height() - margin * 2.0).max(min_size.y),
    );
    let default_size = Vec2::new(
        (viewport.width() - margin * 2.0).clamp(min_size.x, 520.0),
        (viewport.height() - margin * 2.0).clamp(min_size.y, 480.0),
    );
    let size_id = Id::unique("photon_plugin_detail_dialog_size");
    let stored_size = ctx
        .data(|d| d.get_temp::<Vec2>(size_id))
        .unwrap_or(default_size);
    let cur_size = Vec2::new(
        stored_size.x.clamp(min_size.x, max_size.x),
        stored_size.y.clamp(min_size.y, max_size.y),
    );
    let width = cur_size.x;
    let fixed_h = cur_size.y;
    let init_pos = Pos2::new(
        (viewport.center().x - width * 0.5).max(viewport.left() + margin),
        (viewport.center().y - fixed_h * 0.5).max(viewport.top() + margin),
    );
    let mut win_open = *open;
    let mut close_from_footer = false;
    let footer_spec = DialogFooterSpec::restore_ok_cancel_apply(is_dirty);
    let win_id = Id::unique("photon_plugin_detail_settings_win");
    let tab_id = win_id.with(("tab", &plugin.id));
    let mut br_drag_delta = Vec2::ZERO;
    let margin_outset = frame.inner_margin.right as f32;

    refresh_param_field_conditions(draft_params);
    let has_visible_options = draft_params.iter().any(|f| f.visible);

    let mut tabs: Vec<(&'static str, &'static str)> = Vec::new();
    if has_visible_options {
        tabs.push(("options", "Options"));
    }
    if !plugin.models.is_empty() {
        tabs.push(("models", "Models"));
    }
    tabs.push(("env", "Environment"));

    let mut active_tab = ctx
        .data(|d| d.get_temp::<usize>(tab_id))
        .unwrap_or(0)
        .min(tabs.len().saturating_sub(1));

    Window::new(format!("{} Settings", plugin.name))
        .id(win_id)
        .order(Order::Tooltip)
        .open(&mut win_open)
        .collapsible(false)
        .resizable(false)
        .constrain_to(viewport.shrink(margin))
        .default_pos(init_pos)
        .fixed_size(cur_size)
        .frame(frame)
        .show(ctx, |ui| {
            let inner_w = ui.available_width().max(120.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (idx, (_, label)) in tabs.iter().enumerate() {
                    if button(
                        ui,
                        label,
                        None,
                        ButtonVariant::Toggle {
                            active: idx == active_tab,
                        },
                        true,
                    )
                    .clicked()
                    {
                        active_tab = idx;
                    }
                }
            });
            ui.add_space(6.0);
            let (sep_r, _) = ui.allocate_exact_size(Vec2::new(inner_w, 1.0), Sense::hover());
            ui.painter().line_segment(
                [
                    Pos2::new(sep_r.left(), sep_r.center().y),
                    Pos2::new(sep_r.right(), sep_r.center().y),
                ],
                Stroke::new(1.0, pal.border),
            );
            ui.add_space(8.0);

            let body_h = (ui.available_height() - DesignTokens::CONTROL_HEIGHT - 16.0).max(80.0);
            let active_key = tabs.get(active_tab).map(|(k, _)| *k).unwrap_or("options");
            egui::ScrollArea::vertical()
                .id_salt(("photon_plugin_detail_scroll", active_key))
                .max_height(body_h)
                .auto_shrink([false, false])
                .show(ui, |ui| match active_key {
                    "options" => {
                        for field in draft_params.iter_mut() {
                            param_control(ui, &plugin.id, field);
                        }
                    }
                    "models" => {
                        section_heading(ui, "AI Models");
                        ui.add_space(4.0);
                        for model in &plugin.models {
                            let row_frame = Frame::NONE
                                .fill(pal.bg_elevated)
                                .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
                                .stroke(Stroke::new(1.0, pal.border))
                                .inner_margin(Margin::symmetric(8, 6));
                            row_frame.show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        let w = (ui.available_width() - 120.0).max(90.0);
                                        truncated_label(
                                            ui,
                                            RichText::new(&model.name)
                                                .strong()
                                                .color(pal.text_primary),
                                            w,
                                        );
                                        let size_lbl = if model.installed && model.bytes_on_disk > 0
                                        {
                                            format!(
                                                "Installed ({})",
                                                format_bytes(model.bytes_on_disk)
                                            )
                                        } else if model.size_bytes > 0 {
                                            format!(
                                                "Download size: {}",
                                                format_bytes(model.size_bytes)
                                            )
                                        } else {
                                            "Downloadable AI model".to_owned()
                                        };
                                        truncated_label(
                                            ui,
                                            RichText::new(size_lbl)
                                                .size(DesignTokens::TEXT_CAPTION)
                                                .color(if model.installed {
                                                    pal.accent
                                                } else {
                                                    pal.text_muted
                                                }),
                                            w,
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        match &model.download_state {
                                            PluginModelDownloadState::Downloading { .. } => {
                                                if button(
                                                    ui,
                                                    "Cancel",
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    outcome.cancel_download_model_id =
                                                        Some(model.id.clone());
                                                }
                                            }
                                            PluginModelDownloadState::Failed(_) => {
                                                let can_dl = !model.url.trim().is_empty();
                                                if button(
                                                    ui,
                                                    "Retry",
                                                    Some(Icon::ArrowDown),
                                                    ButtonVariant::Primary,
                                                    can_dl,
                                                )
                                                .clicked()
                                                {
                                                    outcome.download_model_id =
                                                        Some(model.id.clone());
                                                }
                                            }
                                            PluginModelDownloadState::Idle if model.installed => {
                                                if button(
                                                    ui,
                                                    "Delete",
                                                    Some(Icon::Trash),
                                                    ButtonVariant::Secondary,
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    outcome.delete_model_id =
                                                        Some(model.id.clone());
                                                }
                                            }
                                            PluginModelDownloadState::Idle => {
                                                let can_dl = !model.url.trim().is_empty();
                                                if button(
                                                    ui,
                                                    "Download",
                                                    Some(Icon::ArrowDown),
                                                    ButtonVariant::Primary,
                                                    can_dl,
                                                )
                                                .clicked()
                                                {
                                                    outcome.download_model_id =
                                                        Some(model.id.clone());
                                                }
                                            }
                                        }
                                    });
                                });
                                if !model.description.trim().is_empty() {
                                    ui.label(
                                        RichText::new(&model.description)
                                            .size(DesignTokens::TEXT_CAPTION)
                                            .color(pal.text_muted),
                                    );
                                }
                                match &model.download_state {
                                    PluginModelDownloadState::Downloading {
                                        downloaded_bytes,
                                        total_bytes,
                                    } => {
                                        let pct = if *total_bytes > 0 {
                                            (*downloaded_bytes as f32 / *total_bytes as f32)
                                                .clamp(0.0, 1.0)
                                        } else {
                                            0.0
                                        };
                                        let bar_w = ui.available_width();
                                        let (bar_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(bar_w, 4.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().rect_filled(bar_rect, 2.0, pal.bg_canvas);
                                        ui.painter().rect_filled(
                                            Rect::from_min_size(
                                                bar_rect.min,
                                                Vec2::new(bar_w * pct, 4.0),
                                            ),
                                            2.0,
                                            pal.accent,
                                        );
                                        let prog_lbl = if *total_bytes > 0 {
                                            format!(
                                                "Downloading {:.0}% ({} / {})",
                                                pct * 100.0,
                                                format_bytes(*downloaded_bytes),
                                                format_bytes(*total_bytes)
                                            )
                                        } else {
                                            format!(
                                                "Downloading {}",
                                                format_bytes(*downloaded_bytes)
                                            )
                                        };
                                        ui.label(
                                            RichText::new(prog_lbl)
                                                .size(DesignTokens::TEXT_CAPTION)
                                                .color(pal.text_muted),
                                        );
                                    }
                                    PluginModelDownloadState::Failed(err) => {
                                        truncated_label(
                                            ui,
                                            RichText::new(format!("Download failed: {err}"))
                                                .size(DesignTokens::TEXT_CAPTION)
                                                .color(pal.danger),
                                            ui.available_width(),
                                        );
                                    }
                                    PluginModelDownloadState::Idle => {}
                                }
                            });
                            ui.add_space(4.0);
                        }
                    }
                    _ => {
                        section_heading(ui, "Plugin Info");
                        ui.add_space(4.0);
                        truncated_label(
                            ui,
                            RichText::new(format!(
                                "{} · v{} · {}",
                                plugin.id, plugin.version, plugin.runtime_label
                            ))
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                            ui.available_width(),
                        );
                        if !plugin.install_path.trim().is_empty() {
                            truncated_label(
                                ui,
                                RichText::new(format!("Location: {}", plugin.install_path))
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                                ui.available_width(),
                            );
                        }
                        if !plugin.description.trim().is_empty() {
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(&plugin.description)
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_secondary),
                            );
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                        section_heading(ui, "Python Environment");
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let input_w = (ui.available_width() - 68.0).max(120.0);
                            ui.add_sized(
                                Vec2::new(input_w, DesignTokens::CONTROL_HEIGHT),
                                egui::TextEdit::singleline(draft_python_bin)
                                    .hint_text("Inherit global Python / Shared Venv"),
                            );
                            if button(
                                ui,
                                "Clear",
                                None,
                                ButtonVariant::Secondary,
                                !draft_python_bin.trim().is_empty(),
                            )
                            .clicked()
                            {
                                draft_python_bin.clear();
                            }
                        });
                        if !plugin.python_packages.is_empty() {
                            ui.add_space(6.0);
                            let missing: Vec<String> = plugin
                                .python_packages
                                .iter()
                                .filter(|(_, ok)| !*ok)
                                .map(|(pkg, _)| pkg.clone())
                                .collect();
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                for (pkg, installed) in &plugin.python_packages {
                                    let status_col =
                                        if *installed { pal.accent } else { pal.danger };
                                    let label = if *installed {
                                        format!("{pkg} ✓")
                                    } else {
                                        format!("{pkg} ✗")
                                    };
                                    ui.label(
                                        RichText::new(label)
                                            .size(DesignTokens::TEXT_CAPTION)
                                            .color(status_col),
                                    );
                                }
                            });
                            if !missing.is_empty() {
                                ui.add_space(4.0);
                                let task_active = task_log.is_some_and(|l| l.active);
                                let btn_lbl = if task_active {
                                    "Installing…".to_owned()
                                } else {
                                    format!("Install Missing ({})", missing.len())
                                };
                                if button(
                                    ui,
                                    &btn_lbl,
                                    Some(Icon::Plus),
                                    ButtonVariant::Primary,
                                    !task_active,
                                )
                                .clicked()
                                {
                                    outcome.install_packages = Some(missing);
                                }
                            }
                        }
                        if let Some(log) = task_log
                            && log.should_show()
                        {
                            ui.add_space(6.0);
                            match render_python_task_log_panel(ui, log) {
                                PythonTaskLogAction::Dismiss => {
                                    outcome.dismiss_python_log_clicked = true;
                                }
                                PythonTaskLogAction::Cancel => {
                                    outcome.cancel_python_task_clicked = true;
                                }
                                PythonTaskLogAction::None => {}
                            }
                        }
                    }
                });

            let footer_out = dialog_footer(ui, width - frame.inner_margin.sum().x, &footer_spec);
            if let Some(act) = footer_out.clicked {
                match act {
                    DialogAction::RestoreDefault => outcome.restore_default_clicked = true,
                    DialogAction::Ok => {
                        outcome.ok_clicked = true;
                        close_from_footer = true;
                    }
                    DialogAction::Cancel => {
                        outcome.cancel_clicked = true;
                        close_from_footer = true;
                    }
                    DialogAction::Apply => outcome.apply_clicked = true,
                    DialogAction::Extra(_) => {}
                }
            }

            // Bottom-right corner resize handle (consistent with managed dialogs).
            let content_br = ui.max_rect().max;
            let corner = Pos2::new(content_br.x + margin_outset, content_br.y + margin_outset);
            let grip_rect = Rect::from_min_max(corner - Vec2::splat(16.0), corner);
            let grip_resp = ui.interact(
                grip_rect,
                win_id.with("photon_plugin_detail_br_resize"),
                Sense::drag(),
            );
            if grip_resp.hovered() || grip_resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            }
            if grip_resp.dragged() {
                br_drag_delta = grip_resp.drag_delta();
            }
            let grip_col = if grip_resp.hovered() || grip_resp.dragged() {
                pal.text_primary
            } else {
                pal.text_muted.gamma_multiply(0.75)
            };
            let p = ui.painter();
            p.line_segment(
                [
                    corner + Vec2::new(-11.0, -3.0),
                    corner + Vec2::new(-3.0, -11.0),
                ],
                Stroke::new(1.2, grip_col),
            );
            p.line_segment(
                [
                    corner + Vec2::new(-7.0, -3.0),
                    corner + Vec2::new(-3.0, -7.0),
                ],
                Stroke::new(1.2, grip_col),
            );
        });

    if br_drag_delta != Vec2::ZERO {
        let next_size = Vec2::new(
            (cur_size.x + br_drag_delta.x).clamp(min_size.x, max_size.x),
            (cur_size.y + br_drag_delta.y).clamp(min_size.y, max_size.y),
        );
        ctx.data_mut(|d| d.insert_temp(size_id, next_size));
        ctx.request_repaint();
    }

    *open = win_open && !close_from_footer;
    if !*open {
        ctx.data_mut(|d| {
            d.remove::<Vec2>(size_id);
            d.remove::<usize>(tab_id);
        });
    } else {
        ctx.data_mut(|d| d.insert_temp(tab_id, active_tab));
    }
    outcome
}

/// High-level combined outcome for [`plugins_settings_tab_and_modal`], managing the level-2
/// per-plugin settings modal state inside `egui::Context::data` so host dialogs need no boilerplate.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginsTabControllerOutcome {
    pub refresh_clicked: bool,
    pub install_clicked: bool,
    pub toggled_plugin: Option<(String, bool)>,
    pub remove_plugin: Option<String>,
    pub save_plugin_params: Option<(String, Vec<(String, serde_json::Value)>)>,
    pub download_model: Option<(String, String)>,
    pub cancel_model_download: Option<(String, String)>,
    pub delete_model: Option<(String, String)>,
    pub create_shared_venv_clicked: bool,
    pub browse_global_python_clicked: bool,
    pub save_global_python_bin: Option<Option<String>>,
    pub save_plugin_python_bin: Option<(String, Option<String>)>,
    pub install_plugin_packages: Option<(String, Vec<String>)>,
    pub dismiss_python_log_clicked: bool,
    pub cancel_python_task_clicked: bool,
}

#[derive(Debug, Clone, Default)]
struct PluginModalSessionState {
    open_plugin_id: Option<String>,
    pending_open_plugin_id: Option<String>,
    draft_params: Vec<PluginParamField>,
    draft_python_bin: String,
}

/// Request that the level-2 Per-Plugin Settings modal open automatically for `plugin_id`
/// on the next `render_plugin_detail_modal_step` frame once Settings discovers `plugin_id`.
pub fn request_open_plugin_settings_modal(ctx: &egui::Context, plugin_id: impl Into<String>) {
    let sess_id = Id::unique("photon_plugins_settings_modal_session");
    let pid = plugin_id.into();
    ctx.data_mut(|d| {
        let mut sess = d
            .get_temp::<PluginModalSessionState>(sess_id)
            .unwrap_or_default();
        sess.pending_open_plugin_id = (!pid.trim().is_empty()).then_some(pid);
        d.insert_temp(sess_id, sess);
    });
}

/// Handle the open level-2 (`Order::Tooltip`) per-plugin settings modal BEFORE the parent Settings
/// dialog runs so `Escape` closes only the level-2 modal.
pub fn render_plugin_detail_modal_step(
    ctx: &egui::Context,
    settings_open: bool,
    plugins: &[PluginManagementEntry],
    out: &mut PluginsTabControllerOutcome,
) {
    render_plugin_detail_modal_step_with_log(ctx, settings_open, plugins, None, out);
}

/// Handle the open level-2 (`Order::Tooltip`) per-plugin settings modal with optional live Python task log.
pub fn render_plugin_detail_modal_step_with_log(
    ctx: &egui::Context,
    settings_open: bool,
    plugins: &[PluginManagementEntry],
    task_log: Option<&PluginPythonTaskLogUi>,
    out: &mut PluginsTabControllerOutcome,
) {
    let sess_id = Id::unique("photon_plugins_settings_modal_session");
    let mut sess = if !settings_open {
        ctx.data_mut(|d| d.remove::<PluginModalSessionState>(sess_id));
        return;
    } else {
        ctx.data(|d| d.get_temp::<PluginModalSessionState>(sess_id))
            .unwrap_or_default()
    };

    if let Some(pending_pid) = sess.pending_open_plugin_id.clone()
        && let Some(entry) = plugins.iter().find(|p| p.id == pending_pid)
    {
        sess.open_plugin_id = Some(pending_pid);
        sess.pending_open_plugin_id = None;
        sess.draft_params = entry.params.clone();
        sess.draft_python_bin = entry.python_bin_override.clone().unwrap_or_default();
    }

    if let Some(pid) = sess.open_plugin_id.clone() {
        if let Some(entry) = plugins.iter().find(|p| p.id == pid) {
            let mut open = true;
            let live_py = entry.python_bin_override.as_deref().unwrap_or("").trim();
            let params_dirty = sess
                .draft_params
                .iter()
                .map(|f| (&f.key, &f.value))
                .ne(entry.params.iter().map(|f| (&f.key, &f.value)));
            let is_dirty = params_dirty || sess.draft_python_bin.trim() != live_py;
            let modal_out = plugin_settings_dialog_with_log(
                ctx,
                &mut open,
                entry,
                &mut sess.draft_params,
                &mut sess.draft_python_bin,
                task_log,
                is_dirty,
            );
            if modal_out.dismiss_python_log_clicked {
                out.dismiss_python_log_clicked = true;
            }
            if modal_out.cancel_python_task_clicked {
                out.cancel_python_task_clicked = true;
            }
            if modal_out.restore_default_clicked {
                for field in &mut sess.draft_params {
                    field.value = field.default_value.clone();
                }
                sess.draft_python_bin.clear();
            }
            if modal_out.apply_clicked || modal_out.ok_clicked {
                let pairs = sess
                    .draft_params
                    .iter()
                    .map(|f| (f.key.clone(), f.json_value()))
                    .collect();
                out.save_plugin_params = Some((pid.clone(), pairs));
                if sess.draft_python_bin.trim() != live_py {
                    let clean = sess.draft_python_bin.trim();
                    out.save_plugin_python_bin =
                        Some((pid.clone(), (!clean.is_empty()).then(|| clean.to_owned())));
                }
            }
            if let Some(mid) = modal_out.download_model_id {
                out.download_model = Some((pid.clone(), mid));
            }
            if let Some(mid) = modal_out.cancel_download_model_id {
                out.cancel_model_download = Some((pid.clone(), mid));
            }
            if let Some(mid) = modal_out.delete_model_id {
                out.delete_model = Some((pid.clone(), mid));
            }
            if let Some(pkgs) = modal_out.install_packages {
                out.install_plugin_packages = Some((pid.clone(), pkgs));
            }
            if !open || modal_out.cancel_clicked || modal_out.ok_clicked {
                sess.open_plugin_id = None;
                sess.draft_params.clear();
                sess.draft_python_bin.clear();
            }
        } else {
            sess.open_plugin_id = None;
            sess.draft_params.clear();
            sess.draft_python_bin.clear();
        }
    }

    ctx.data_mut(|d| d.insert_temp(sess_id, sess));
}

/// Render the shared `Plugins` tab inside Settings and open the level-2 modal session when clicked.
pub fn render_plugins_tab_step(
    ctx: &egui::Context,
    ui: &mut Ui,
    plugins: &[PluginManagementEntry],
    rejected_summary: Option<&str>,
    notice: Option<&str>,
    busy: bool,
    out: &mut PluginsTabControllerOutcome,
) {
    let sess_id = Id::unique("photon_plugins_settings_modal_session");
    let tab_out = plugins_management_section(ui, plugins, rejected_summary, notice, busy);
    out.refresh_clicked |= tab_out.refresh_clicked;
    out.install_clicked |= tab_out.install_clicked;
    if tab_out.toggled_plugin.is_some() {
        out.toggled_plugin = tab_out.toggled_plugin;
    }
    if tab_out.remove_plugin.is_some() {
        out.remove_plugin = tab_out.remove_plugin.clone();
    }

    ctx.data_mut(|d| {
        let mut sess = d
            .get_temp::<PluginModalSessionState>(sess_id)
            .unwrap_or_default();
        if let Some(ref removed_id) = tab_out.remove_plugin
            && sess.open_plugin_id.as_deref() == Some(removed_id.as_str())
        {
            sess.open_plugin_id = None;
            sess.draft_params.clear();
            sess.draft_python_bin.clear();
        }
        if let Some(pid) = tab_out.open_plugin_settings
            && let Some(entry) = plugins.iter().find(|p| p.id == pid)
        {
            sess.open_plugin_id = Some(pid);
            sess.draft_params = entry.params.clone();
            sess.draft_python_bin = entry.python_bin_override.clone().unwrap_or_default();
        }
        d.insert_temp(sess_id, sess);
    });
}

// ---------------------------------------------------------------------------
// Generic Declarative Plugin Sidebar Panel View-Models & Renderer (L2)
// ---------------------------------------------------------------------------

/// Action button descriptor rendered inside [`render_plugin_panel_body`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPanelActionView {
    pub id: String,
    pub label: String,
    pub icon: Option<Icon>,
    pub primary: bool,
    pub enabled: bool,
}

/// Key-value metadata section rendered with [`key_value_row`] inside [`render_plugin_panel_body`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginKvSectionView {
    pub title: String,
    pub rows: Vec<(String, String)>,
}

/// Scrollable text output block rendered inside [`render_plugin_panel_body`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginTextBlockView {
    pub title: String,
    pub text: String,
    pub copyable: bool,
}

/// One selectable/toggleable region entry inside [`PluginPanelRegionToolView`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginRegionItemView {
    pub id: String,
    pub label: String,
    pub preview: String,
    pub selected: bool,
    pub visible: bool,
}

/// Generic region-tool state for plugins that operate on canvas regions (e.g., marquee select,
/// split source/target text pair, and per-region overlay list) without hardcoding any plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPanelRegionToolView {
    pub enabled: bool,
    /// `false` = region selection/draw mode, `true` = pointer pan/select mode.
    pub pointer_mode: bool,
    pub can_arm: bool,
    pub status_text: String,
    pub source_title: String,
    pub source_meta: String,
    pub source_text: String,
    pub source_placeholder: String,
    pub target_title: String,
    pub target_meta: String,
    pub target_text: String,
    pub target_placeholder: String,
    pub regions_title: String,
    pub regions: Vec<PluginRegionItemView>,
    pub can_retry_selected: bool,
    pub has_clearable_regions: bool,
    pub target_disabled: bool,
}

/// Pure UI view-model consumed by [`render_plugin_panel_body`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginPanelViewModel {
    pub plugin_id: String,
    pub panel_id: String,
    pub description: String,
    pub has_options: bool,
    pub options_open: bool,
    pub actions: Vec<PluginPanelActionView>,
    pub active_job: Option<PluginJobProgress>,
    pub notice: Option<(String, InlineNoticeTone)>,
    pub kv_sections: Vec<PluginKvSectionView>,
    pub text_blocks: Vec<PluginTextBlockView>,
    pub open_paths: Vec<String>,
    pub region_tool: Option<PluginPanelRegionToolView>,
}

/// Semantic bounds emitted by [`render_plugin_panel_body`] for `ui-tree` / automation.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginPanelSemanticItem {
    pub id: String,
    pub role: &'static str,
    pub label: String,
    pub rect: Rect,
    pub enabled: bool,
    pub selected: bool,
    pub value: Option<String>,
}

/// User interactions returned by [`render_plugin_panel_body`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginPanelOutcome {
    pub clicked_action_id: Option<String>,
    pub cancel_job_clicked: bool,
    pub open_settings_clicked: bool,
    pub options_clicked: bool,
    pub options_button_rect: Option<Rect>,
    pub changed_param: Option<(String, serde_json::Value)>,
    pub swap_params: Option<(String, String)>,
    pub open_path_clicked: Option<String>,
    pub copy_text_clicked: Option<String>,
    pub tool_mode_toggled: Option<bool>,
    pub region_selected: Option<String>,
    pub region_toggled_visibility: Option<String>,
    pub region_retry: Option<String>,
    pub region_delete: Option<String>,
    pub region_clear_all: bool,
}

fn render_panel_text_well(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    text: &str,
    placeholder: &str,
    max_h: f32,
) {
    let pal = active_palette(ui.ctx());
    let well_w = ui.available_width().max(120.0);
    Frame::NONE
        .fill(pal.bg_canvas)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
        .inner_margin(Margin::same(DesignTokens::SPACE_SM as i8))
        .show(ui, |ui| {
            let inner_w = (well_w - DesignTokens::SPACE_SM * 2.0 - 2.0).max(80.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_min_height(44.0);
            egui::ScrollArea::vertical()
                .id_salt(id_salt)
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    if text.trim().is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(placeholder)
                                    .size(DesignTokens::TEXT_CAPTION)
                                    .color(pal.text_muted),
                            )
                            .wrap(),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .size(DesignTokens::TEXT_CONTROL)
                                    .color(pal.text_primary),
                            )
                            .wrap(),
                        );
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn push_panel_semantic(
    semantic_items: &mut Vec<PluginPanelSemanticItem>,
    id: String,
    role: &'static str,
    label: impl Into<String>,
    resp: &egui::Response,
    enabled: bool,
    selected: bool,
    value: Option<String>,
) {
    semantic_items.push(PluginPanelSemanticItem {
        id,
        role,
        label: label.into(),
        rect: resp.rect,
        enabled,
        selected,
        value,
    });
}

/// Render a generic, declarative plugin sidebar panel body obeying all 13 UI rules:
/// - No nested card frames (flat rows + recessed `bg_canvas` text wells only)
/// - `DesignTokens::CONTROL_HEIGHT` (`28.0 pt`) interactive controls
/// - Right-aligned controls and action buttons
/// - Emits [`PluginPanelSemanticItem`] records for every interactive element
/// - Ends with [`sidebar_spring`] to absorb remaining vertical space cleanly
pub fn render_plugin_panel_body(
    ui: &mut Ui,
    vm: &PluginPanelViewModel,
    params: &mut [PluginParamField],
    semantic_items: &mut Vec<PluginPanelSemanticItem>,
) -> PluginPanelOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = PluginPanelOutcome::default();
    let ctrl_h = DesignTokens::CONTROL_HEIGHT;

    // 1. Top strip: optional Region/Pointer tool strip + Options + Clear + Plugin Settings
    if let Some(rt) = &vm.region_tool {
        let row_w = ui.available_width().max(180.0);
        let right_btn_count = 1.0
            + if vm.has_options { 1.0 } else { 0.0 }
            + if rt.has_clearable_regions || !rt.regions.is_empty() {
                1.0
            } else {
                0.0
            };
        let right_w =
            ctrl_h * right_btn_count + DesignTokens::SPACE_XS * (right_btn_count - 1.0).max(0.0);
        let seg_w = (row_w - right_w - DesignTokens::SPACE_SM).clamp(112.0, 210.0);

        ui.allocate_ui_with_layout(
            Vec2::new(row_w, ctrl_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                let seg_opts = [
                    SegmentOption {
                        id: "region",
                        label: "Region",
                        icon: Some(Icon::SelectRect),
                        tooltip: "Select region on canvas",
                    },
                    SegmentOption {
                        id: "pointer",
                        label: "Pointer",
                        icon: Some(Icon::Hand),
                        tooltip: "Pan and select existing overlays",
                    },
                ];
                let seg_out = segmented_control_sized(
                    ui,
                    &seg_opts,
                    if rt.pointer_mode { 1 } else { 0 },
                    seg_w,
                    ctrl_h,
                );
                let region_can_use = rt.enabled && rt.can_arm;
                if let Some(&rect) = seg_out.item_rects.first() {
                    semantic_items.push(PluginPanelSemanticItem {
                        id: format!("plugin-{}-tool-region", vm.panel_id),
                        role: "button",
                        label: "Region Tool".to_owned(),
                        rect,
                        enabled: region_can_use,
                        selected: !rt.pointer_mode,
                        value: Some(if !rt.pointer_mode { "region" } else { "idle" }.to_owned()),
                    });
                }
                if let Some(&rect) = seg_out.item_rects.get(1) {
                    semantic_items.push(PluginPanelSemanticItem {
                        id: format!("plugin-{}-tool-pointer", vm.panel_id),
                        role: "button",
                        label: "Pointer Tool".to_owned(),
                        rect,
                        enabled: true,
                        selected: rt.pointer_mode,
                        value: Some(if rt.pointer_mode { "pointer" } else { "idle" }.to_owned()),
                    });
                }
                if let Some(clicked_idx) = seg_out.clicked_index {
                    match clicked_idx {
                        0 if region_can_use => outcome.tool_mode_toggled = Some(false),
                        1 => outcome.tool_mode_toggled = Some(true),
                        _ => {}
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                    let settings_r = toolbar_icon_button(
                        ui,
                        Icon::Settings,
                        false,
                        true,
                        "Plugin Settings",
                        ctrl_h,
                    );
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-settings", vm.panel_id),
                        "button",
                        "Plugin Settings",
                        &settings_r,
                        true,
                        false,
                        (!vm.plugin_id.is_empty()).then(|| vm.plugin_id.clone()),
                    );
                    if settings_r.clicked() {
                        outcome.open_settings_clicked = true;
                    }

                    if vm.has_options {
                        let opt_r = toolbar_icon_button(
                            ui,
                            Icon::Sliders,
                            vm.options_open,
                            true,
                            "Panel Options",
                            ctrl_h,
                        );
                        push_panel_semantic(
                            semantic_items,
                            format!("plugin-{}-options", vm.panel_id),
                            "button",
                            "Panel Options",
                            &opt_r,
                            true,
                            vm.options_open,
                            None,
                        );
                        outcome.options_button_rect = Some(opt_r.rect);
                        if opt_r.clicked() {
                            outcome.options_clicked = true;
                        }
                    }

                    if rt.has_clearable_regions || !rt.regions.is_empty() {
                        let clear_r = toolbar_icon_button(
                            ui,
                            Icon::Trash,
                            false,
                            rt.has_clearable_regions,
                            "Clear All Regions",
                            ctrl_h,
                        );
                        push_panel_semantic(
                            semantic_items,
                            format!("plugin-{}-clear-all", vm.panel_id),
                            "button",
                            "Clear All Regions",
                            &clear_r,
                            rt.has_clearable_regions,
                            false,
                            None,
                        );
                        if rt.has_clearable_regions && clear_r.clicked() {
                            outcome.region_clear_all = true;
                        }
                    }
                });
            },
        );

        if !rt.status_text.trim().is_empty() {
            ui.add_space(DesignTokens::SPACE_XS);
            truncated_label(
                ui,
                RichText::new(&rt.status_text)
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
                ui.available_width(),
            );
        }
    } else {
        let row_w = ui.available_width().max(120.0);
        let right_btn_count = if vm.has_options { 2.0 } else { 1.0 };
        let right_w =
            ctrl_h * right_btn_count + DesignTokens::SPACE_XS * (right_btn_count - 1.0).max(0.0);
        ui.horizontal(|ui| {
            let desc_w = (row_w - right_w - DesignTokens::SPACE_SM).max(60.0);
            ui.allocate_ui_with_layout(
                Vec2::new(desc_w, ctrl_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    section_heading(ui, "Parameters");
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                let settings_r =
                    toolbar_icon_button(ui, Icon::Settings, false, true, "Plugin Settings", ctrl_h);
                push_panel_semantic(
                    semantic_items,
                    format!("plugin-{}-settings", vm.panel_id),
                    "button",
                    "Plugin Settings",
                    &settings_r,
                    true,
                    false,
                    (!vm.plugin_id.is_empty()).then(|| vm.plugin_id.clone()),
                );
                if settings_r.clicked() {
                    outcome.open_settings_clicked = true;
                }
                if vm.has_options {
                    let opt_r = toolbar_icon_button(
                        ui,
                        Icon::Sliders,
                        vm.options_open,
                        true,
                        "Panel Options",
                        ctrl_h,
                    );
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-options", vm.panel_id),
                        "button",
                        "Panel Options",
                        &opt_r,
                        true,
                        vm.options_open,
                        None,
                    );
                    outcome.options_button_rect = Some(opt_r.rect);
                    if opt_r.clicked() {
                        outcome.options_clicked = true;
                    }
                }
            });
        });
    }

    // 2. Optional inline notice banner
    if let Some((msg, tone)) = &vm.notice
        && !msg.trim().is_empty()
    {
        ui.add_space(DesignTokens::SPACE_XS);
        inline_notice_banner(ui, msg, *tone);
    }

    // 3. Declarative parameters (`param_control` -> `setting_row` / `setting_toggle_row`)
    if params.iter().any(|p| p.visible) {
        ui.add_space(DesignTokens::SPACE_SM);
        ui.separator();
        ui.add_space(DesignTokens::SPACE_XS);
        for field in params.iter_mut() {
            if !field.visible {
                continue;
            }
            let key = field.key.clone();
            let label = field.label.clone();
            let enabled = field.enabled;
            let swap_partner = field.swap_with.clone();
            let scope = ui.scope(|ui| param_control_with_swap(ui, &vm.plugin_id, field));
            let (changed, swap_clicked) = scope.inner;
            if changed {
                outcome.changed_param = Some((key.clone(), field.json_value()));
            }
            if swap_clicked && let Some(partner) = swap_partner {
                outcome.swap_params = Some((key.clone(), partner));
            }
            semantic_items.push(PluginPanelSemanticItem {
                id: format!("plugin-param-{}-{}", vm.plugin_id, key),
                role: "control",
                label,
                rect: scope.response.rect,
                enabled,
                selected: false,
                value: Some(field.value.clone()),
            });
        }
    }

    // 4. Panel actions (right-aligned, wrapping cleanly on narrow panels)
    if !vm.actions.is_empty() {
        ui.add_space(DesignTokens::SPACE_XS);
        let row_w = ui.available_width().max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, ctrl_h),
            Layout::right_to_left(Align::Center).with_main_wrap(true),
            |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(DesignTokens::SPACE_XS);
                for act in vm.actions.iter().rev() {
                    let variant = if act.primary {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    };
                    let resp = button(ui, &act.label, act.icon, variant, act.enabled);
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-action-{}", vm.panel_id, act.id),
                        "button",
                        &act.label,
                        &resp,
                        act.enabled,
                        false,
                        None,
                    );
                    if act.enabled && resp.clicked() {
                        outcome.clicked_action_id = Some(act.id.clone());
                    }
                }
            },
        );
    }

    // 5. Active background job progress
    if let Some(progress) = &vm.active_job {
        ui.add_space(DesignTokens::SPACE_XS);
        let job_out = plugin_job_progress_row(ui, progress, true);
        if job_out.cancel_clicked {
            outcome.cancel_job_clicked = true;
        }
    }

    // 6. Optional Region Tool split source/target text pair + region list
    if let Some(rt) = &vm.region_tool {
        ui.add_space(DesignTokens::SPACE_SM);
        ui.separator();
        ui.add_space(DesignTokens::SPACE_XS);

        // Source text well
        let source_title = if rt.source_title.trim().is_empty() {
            "Original"
        } else {
            rt.source_title.as_str()
        };
        let row_w = ui.available_width().max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, ctrl_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    RichText::new(source_title)
                        .size(DesignTokens::TEXT_CONTROL)
                        .strong()
                        .color(pal.text_primary),
                );
                if !rt.source_meta.trim().is_empty() {
                    ui.label(
                        RichText::new(&rt.source_meta)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copy_enabled = !rt.source_text.is_empty();
                    let copy_r = toolbar_icon_button(
                        ui,
                        Icon::Copy,
                        false,
                        copy_enabled,
                        "Copy Text",
                        ctrl_h,
                    );
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-copy-source", vm.panel_id),
                        "button",
                        format!("Copy {source_title}"),
                        &copy_r,
                        copy_enabled,
                        false,
                        None,
                    );
                    if copy_enabled && copy_r.clicked() {
                        outcome.copy_text_clicked = Some(rt.source_text.clone());
                    }
                });
            },
        );
        render_panel_text_well(
            ui,
            ("plugin_panel_source_well", &vm.plugin_id, &vm.panel_id),
            &rt.source_text,
            if rt.source_placeholder.trim().is_empty() {
                "Select a region on the canvas."
            } else {
                rt.source_placeholder.as_str()
            },
            84.0,
        );

        ui.add_space(DesignTokens::SPACE_SM);

        // Target text well
        let target_title = if rt.target_title.trim().is_empty() {
            "Translated"
        } else {
            rt.target_title.as_str()
        };
        let row_w = ui.available_width().max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, ctrl_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    RichText::new(target_title)
                        .size(DesignTokens::TEXT_CONTROL)
                        .strong()
                        .color(pal.text_primary),
                );
                if !rt.target_meta.trim().is_empty() {
                    ui.label(
                        RichText::new(&rt.target_meta)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                    let copy_enabled = !rt.target_text.is_empty();
                    let copy_r = toolbar_icon_button(
                        ui,
                        Icon::Copy,
                        false,
                        copy_enabled,
                        "Copy Output",
                        ctrl_h,
                    );
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-copy-target", vm.panel_id),
                        "button",
                        format!("Copy {target_title}"),
                        &copy_r,
                        copy_enabled,
                        false,
                        None,
                    );
                    if copy_enabled && copy_r.clicked() {
                        outcome.copy_text_clicked = Some(rt.target_text.clone());
                    }

                    let retry_r = toolbar_icon_button(
                        ui,
                        Icon::Refresh,
                        false,
                        rt.can_retry_selected,
                        "Retry Selected Region",
                        ctrl_h,
                    );
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-retry-selected", vm.panel_id),
                        "button",
                        "Retry Selected Region",
                        &retry_r,
                        rt.can_retry_selected,
                        false,
                        None,
                    );
                    if rt.can_retry_selected && retry_r.clicked() {
                        let target_id = rt
                            .regions
                            .iter()
                            .find(|r| r.selected)
                            .or_else(|| rt.regions.last())
                            .map(|r| r.id.clone());
                        outcome.region_retry = target_id;
                    }
                });
            },
        );
        render_panel_text_well(
            ui,
            ("plugin_panel_target_well", &vm.plugin_id, &vm.panel_id),
            if rt.target_disabled {
                ""
            } else {
                &rt.target_text
            },
            if rt.target_placeholder.trim().is_empty() {
                "Processed output will appear here."
            } else {
                rt.target_placeholder.as_str()
            },
            84.0,
        );

        // Regions list (flat rows, zero nested card frames)
        ui.add_space(DesignTokens::SPACE_SM);
        ui.separator();
        ui.add_space(DesignTokens::SPACE_XS);
        let regions_title = if rt.regions_title.trim().is_empty() {
            "Regions"
        } else {
            rt.regions_title.as_str()
        };
        let row_w = ui.available_width().max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, ctrl_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                section_heading(ui, regions_title);
                if !rt.regions.is_empty() {
                    ui.label(
                        RichText::new(format!("({})", rt.regions.len()))
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_muted),
                    );
                }
                if !rt.regions.is_empty() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let clear_r = button(
                            ui,
                            "Clear",
                            Some(Icon::Trash),
                            ButtonVariant::Ghost,
                            rt.has_clearable_regions,
                        );
                        push_panel_semantic(
                            semantic_items,
                            format!("plugin-{}-clear-regions", vm.panel_id),
                            "button",
                            "Clear Regions",
                            &clear_r,
                            rt.has_clearable_regions,
                            false,
                            None,
                        );
                        if rt.has_clearable_regions && clear_r.clicked() {
                            outcome.region_clear_all = true;
                        }
                    });
                }
            },
        );

        if rt.regions.is_empty() {
            ui.label(
                RichText::new("No regions drawn yet.")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt(("plugin_panel_regions", &vm.plugin_id, &vm.panel_id))
                .max_height(160.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (idx, item) in rt.regions.iter().enumerate() {
                        let item_w = ui.available_width().max(120.0);
                        let actions_w = ctrl_h * 3.0 + DesignTokens::SPACE_XS * 2.0;
                        let text_w = (item_w - actions_w - DesignTokens::SPACE_SM).max(56.0);
                        let row_resp = ui.allocate_ui_with_layout(
                            Vec2::new(item_w, ctrl_h),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                let row_rect = ui.max_rect();
                                if item.selected {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        CornerRadius::same(DesignTokens::RADIUS_SM),
                                        pal.bg_selected,
                                    );
                                }
                                let summary = if item.preview.trim().is_empty() {
                                    item.label.clone()
                                } else {
                                    format!("{} · {}", item.label, item.preview)
                                };
                                let select_r = ui
                                    .allocate_ui_with_layout(
                                        Vec2::new(text_w, ctrl_h),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.add_space(DesignTokens::SPACE_XS);
                                            let lbl = truncated_label(
                                                ui,
                                                RichText::new(&summary)
                                                    .size(DesignTokens::TEXT_CAPTION)
                                                    .color(if item.selected {
                                                        pal.text_primary
                                                    } else {
                                                        pal.text_secondary
                                                    }),
                                                (text_w - DesignTokens::SPACE_XS).max(40.0),
                                            );
                                            lbl.interact(Sense::click())
                                        },
                                    )
                                    .inner;
                                push_panel_semantic(
                                    semantic_items,
                                    format!("plugin-{}-region-{}", vm.panel_id, idx + 1),
                                    "button",
                                    format!("Select {}", item.label),
                                    &select_r,
                                    true,
                                    item.selected,
                                    Some(item.id.clone()),
                                );
                                if select_r.clicked() {
                                    outcome.region_selected = Some(item.id.clone());
                                }

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                                    let del_r = toolbar_icon_button(
                                        ui,
                                        Icon::Trash,
                                        false,
                                        true,
                                        "Delete Region",
                                        ctrl_h,
                                    );
                                    push_panel_semantic(
                                        semantic_items,
                                        format!("plugin-{}-region-delete-{}", vm.panel_id, idx + 1),
                                        "button",
                                        format!("Delete {}", item.label),
                                        &del_r,
                                        true,
                                        false,
                                        Some(item.id.clone()),
                                    );
                                    if del_r.clicked() {
                                        outcome.region_delete = Some(item.id.clone());
                                    }

                                    let retry_r = toolbar_icon_button(
                                        ui,
                                        Icon::Refresh,
                                        false,
                                        true,
                                        "Retry Region",
                                        ctrl_h,
                                    );
                                    push_panel_semantic(
                                        semantic_items,
                                        format!("plugin-{}-region-retry-{}", vm.panel_id, idx + 1),
                                        "button",
                                        format!("Retry {}", item.label),
                                        &retry_r,
                                        true,
                                        false,
                                        Some(item.id.clone()),
                                    );
                                    if retry_r.clicked() {
                                        outcome.region_retry = Some(item.id.clone());
                                    }

                                    let eye_r = toolbar_icon_button(
                                        ui,
                                        if item.visible {
                                            Icon::Eye
                                        } else {
                                            Icon::EyeOff
                                        },
                                        item.visible,
                                        true,
                                        if item.visible {
                                            "Hide Region Overlay"
                                        } else {
                                            "Show Region Overlay"
                                        },
                                        ctrl_h,
                                    );
                                    push_panel_semantic(
                                        semantic_items,
                                        format!("plugin-{}-region-vis-{}", vm.panel_id, idx + 1),
                                        "button",
                                        format!("Toggle {} Visibility", item.label),
                                        &eye_r,
                                        true,
                                        item.visible,
                                        Some(item.id.clone()),
                                    );
                                    if eye_r.clicked() {
                                        outcome.region_toggled_visibility = Some(item.id.clone());
                                    }
                                });
                            },
                        );
                        let _ = row_resp;
                    }
                });
        }
    }

    // 7. Key-value sections
    for section in &vm.kv_sections {
        ui.add_space(DesignTokens::SPACE_SM);
        ui.separator();
        ui.add_space(DesignTokens::SPACE_XS);
        if !section.title.trim().is_empty() {
            section_heading(ui, &section.title);
            ui.add_space(DesignTokens::SPACE_XS);
        }
        for (k, v) in &section.rows {
            key_value_row(ui, k, v);
        }
    }

    // 8. Generic text blocks
    for (idx, block) in vm.text_blocks.iter().enumerate() {
        ui.add_space(DesignTokens::SPACE_SM);
        ui.separator();
        ui.add_space(DesignTokens::SPACE_XS);
        let row_w = ui.available_width().max(120.0);
        ui.allocate_ui_with_layout(
            Vec2::new(row_w, ctrl_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                section_heading(ui, &block.title);
                if block.copyable {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_copy = !block.text.is_empty();
                        let copy_r =
                            button(ui, "Copy", Some(Icon::Copy), ButtonVariant::Ghost, can_copy);
                        push_panel_semantic(
                            semantic_items,
                            format!("plugin-{}-copy-block-{}", vm.panel_id, idx),
                            "button",
                            format!("Copy {}", block.title),
                            &copy_r,
                            can_copy,
                            false,
                            None,
                        );
                        if can_copy && copy_r.clicked() {
                            outcome.copy_text_clicked = Some(block.text.clone());
                        }
                    });
                }
            },
        );
        render_panel_text_well(
            ui,
            ("plugin_panel_text_block", &vm.plugin_id, &vm.panel_id, idx),
            &block.text,
            "No output yet.",
            120.0,
        );
    }

    // 9. Openable output paths
    if !vm.open_paths.is_empty() {
        ui.add_space(DesignTokens::SPACE_SM);
        ui.separator();
        ui.add_space(DesignTokens::SPACE_XS);
        section_heading(ui, "Outputs");
        ui.add_space(DesignTokens::SPACE_XS);
        for (idx, path) in vm.open_paths.iter().enumerate() {
            let row_w = ui.available_width().max(120.0);
            ui.allocate_ui_with_layout(
                Vec2::new(row_w, ctrl_h),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
                    let open_r = button(
                        ui,
                        "Open",
                        Some(Icon::ExternalOpen),
                        ButtonVariant::Secondary,
                        true,
                    );
                    push_panel_semantic(
                        semantic_items,
                        format!("plugin-{}-open-path-{}", vm.panel_id, idx),
                        "button",
                        "Open Output",
                        &open_r,
                        true,
                        false,
                        Some(path.clone()),
                    );
                    if open_r.clicked() {
                        outcome.open_path_clicked = Some(path.clone());
                    }
                    let path_w = ui.available_width().max(48.0);
                    truncated_label(
                        ui,
                        RichText::new(path)
                            .size(DesignTokens::TEXT_CAPTION)
                            .color(pal.text_secondary),
                        path_w,
                    );
                },
            );
        }
    }

    // 10. Docked spring absorbs trailing vertical slack
    sidebar_spring(ui);
    outcome
}

// ---------------------------------------------------------------------------
// Context-menu section builder (shared across apps)
// ---------------------------------------------------------------------------

/// Mirrors `fw_protocol::plugin::PluginContextPlacement` without depending on `fw-*`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PluginContextMenuPlacement {
    QuickAction,
    #[default]
    PluginsSubmenu,
}

/// View descriptor for one plugin context-menu contribution.
#[derive(Debug, Clone)]
pub struct PluginContextMenuEntryView<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub shortcut: Option<&'a str>,
    pub icon: Option<Icon>,
    pub enabled: bool,
    pub active: bool,
    pub placement: PluginContextMenuPlacement,
    pub submenu: Option<&'a str>,
}

/// Partitioned context-menu entries for plugins:
/// - `quick_actions`: items placed directly in the context menu's dedicated quick-action region.
/// - `plugins_submenu`: `Plugins` submenu (`None` when no submenu items are registered).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginContextMenuSections {
    pub quick_actions: Vec<OwnedPopupMenuEntry>,
    pub plugins_submenu: Option<OwnedPopupMenuEntry>,
}

/// Build the dedicated plugin quick-action entries and `Plugins` submenu from `items`.
/// Both sections stay empty / `None` when nothing is registered so the host hides them cleanly.
pub fn build_plugin_context_menu_sections(
    items: &[PluginContextMenuEntryView<'_>],
) -> PluginContextMenuSections {
    let mut quick_actions = Vec::new();
    let mut ungrouped_sub: Vec<OwnedPopupMenuEntry> = Vec::new();
    let mut grouped_sub: Vec<(String, Vec<OwnedPopupMenuEntry>)> = Vec::new();

    for entry in items {
        let mut row = OwnedPopupMenuItem::new(entry.id, entry.label)
            .with_enabled(entry.enabled)
            .with_active(entry.active)
            .with_icon(entry.icon.or(Some(Icon::Grid)));
        if let Some(sc) = entry.shortcut {
            row = row.with_shortcut(sc);
        }
        let item_entry = OwnedPopupMenuEntry::item(row);
        match entry.placement {
            PluginContextMenuPlacement::QuickAction => quick_actions.push(item_entry),
            PluginContextMenuPlacement::PluginsSubmenu => {
                if let Some(group) = entry.submenu.map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some((_, list)) = grouped_sub.iter_mut().find(|(g, _)| g == group) {
                        list.push(item_entry);
                    } else {
                        grouped_sub.push((group.to_owned(), vec![item_entry]));
                    }
                } else {
                    ungrouped_sub.push(item_entry);
                }
            }
        }
    }

    let mut plugins_items = ungrouped_sub;
    for (_, group_items) in grouped_sub {
        if !plugins_items.is_empty() {
            plugins_items.push(OwnedPopupMenuEntry::Separator);
        }
        plugins_items.extend(group_items);
    }

    let plugins_submenu = (!plugins_items.is_empty()).then(|| {
        OwnedPopupMenuEntry::submenu(
            "ctx-plugins",
            "Plugins",
            Some(Icon::Grid),
            true,
            plugins_items,
        )
    });

    PluginContextMenuSections {
        quick_actions,
        plugins_submenu,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::install_builtin_noto;
    use egui::{Context, Pos2, Rect, Vec2};

    fn run_ui(build: impl FnOnce(&mut Ui)) {
        let mut build = Some(build);
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 640.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if let Some(build) = build.take() {
                    build(ui);
                }
            });
        });
        out.textures_delta.clear();
    }

    #[test]
    fn protocol_kinds_map_to_renderers() {
        assert_eq!(
            PluginParamKind::from_protocol("bool"),
            PluginParamKind::Bool
        );
        assert_eq!(
            PluginParamKind::from_protocol("language"),
            PluginParamKind::Language
        );
        assert_eq!(
            PluginParamKind::from_protocol("mystery"),
            PluginParamKind::Text
        );
    }

    #[test]
    fn param_fields_serialize_by_kind() {
        let mut boolean =
            PluginParamField::new("denoise", "Denoise", PluginParamKind::Bool, "true");
        assert_eq!(boolean.json_value(), serde_json::Value::Bool(true));
        boolean.value = "false".to_owned();
        assert_eq!(boolean.json_value(), serde_json::Value::Bool(false));

        let int = PluginParamField::new("scale", "Scale", PluginParamKind::Int, "4");
        assert_eq!(int.json_value(), serde_json::Value::from(4));

        let float = PluginParamField::new("threshold", "Threshold", PluginParamKind::Float, "0.5");
        assert_eq!(float.json_value(), serde_json::Value::from(0.5_f32));

        let lang = PluginParamField::new("target", "Target", PluginParamKind::Language, "vi");
        assert_eq!(lang.json_value(), serde_json::Value::from("vi"));
    }

    #[test]
    fn widgets_render_all_states_without_panicking() {
        run_ui(|ui| {
            let mut field =
                PluginParamField::new("target_language", "Target", PluginParamKind::Language, "vi")
                    .with_options(["auto", "vi", "ja"]);
            let _ = param_control(ui, "org.test.p", &mut field);

            let mut many = PluginParamField::new("engine", "Engine", PluginParamKind::Enum, "a")
                .with_options(["a", "b", "c", "d"]);
            let _ = param_control(ui, "org.test.p", &mut many);

            let mut toggle = PluginParamField::new("live", "Live", PluginParamKind::Bool, "false");
            let _ = param_control(ui, "org.test.p", &mut toggle);

            let mut path = PluginParamField::new("out", "Output", PluginParamKind::Path, "/tmp/x");
            let _ = param_control(ui, "org.test.p", &mut path);

            let _ = plugin_catalog_row(
                ui,
                &PluginCatalogEntry {
                    id: "org.test.p".to_owned(),
                    name: "Fixture".to_owned(),
                    version: "0.1.0".to_owned(),
                    detail: "missing photon.cap.region_snapshot.v1".to_owned(),
                    availability: PluginAvailabilityBadge::Incompatible,
                },
                true,
                "Run",
            );

            let outcome = plugin_job_progress_row(
                ui,
                &PluginJobProgress {
                    stage: "OCR".to_owned(),
                    message: "45%".to_owned(),
                    percent: Some(45.0),
                },
                true,
            );
            assert!(!outcome.cancel_clicked);

            let _ = plugin_job_progress_row(
                ui,
                &PluginJobProgress {
                    stage: "Loading model".to_owned(),
                    message: String::new(),
                    percent: None,
                },
                true,
            );

            let _ = plugin_result_card(
                ui,
                "Results",
                &[
                    PluginResultLine {
                        text: "こんにちは".to_owned(),
                        detail: "ja · 0.94".to_owned(),
                        error: false,
                    },
                    PluginResultLine {
                        text: "Timed out".to_owned(),
                        detail: "job_timeout".to_owned(),
                        error: true,
                    },
                ],
                true,
            );
            let _ = plugin_result_card(ui, "Empty", &[], false);
        });
    }

    #[test]
    fn plugins_management_and_detail_modal_render_without_panic() {
        let entries = vec![PluginManagementEntry {
            id: "org.photon.ocr.paddle".to_owned(),
            name: "Paddle OCR".to_owned(),
            version: "1.0.0".to_owned(),
            description: "Local multi-language manga OCR & translation".to_owned(),
            hooks_label: "viewer.image_region_action.v1".to_owned(),
            runtime_label: "Local AI".to_owned(),
            availability: PluginAvailabilityBadge::Available,
            availability_detail: String::new(),
            enabled: true,
            removable: true,
            install_path: "/tmp/plugins/org.photon.ocr.paddle".to_owned(),
            models: vec![PluginModelUiItem {
                id: "jp-v4".to_owned(),
                name: "Manga JP OCR v4".to_owned(),
                description: "Quantized ONNX weights".to_owned(),
                size_bytes: 12 * 1024 * 1024,
                url: "https://example.invalid/jp-v4.onnx".to_owned(),
                installed: false,
                bytes_on_disk: 0,
                download_state: PluginModelDownloadState::Idle,
            }],
            params: vec![PluginParamField::new(
                "threads",
                "Worker Threads",
                PluginParamKind::Int,
                "4",
            )],
            python_bin_override: None,
            python_packages: vec![("rapidocr_onnxruntime".to_owned(), true)],
        }];
        run_ui(|ui| {
            let out = plugins_management_section(ui, &entries, None, Some("Ready"), false);
            assert!(!out.install_clicked);
            assert!(out.open_plugin_settings.is_none());
        });

        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let mut open = true;
        let mut draft = entries[0].params.clone();
        let mut draft_py = String::new();
        let mut modal_out = PluginSettingsModalOutcome::default();
        let mut raw = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 620.0))),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                modal_out = plugin_settings_dialog(
                    ui.ctx(),
                    &mut open,
                    &entries[0],
                    &mut draft,
                    &mut draft_py,
                    false,
                );
            },
        );
        raw.textures_delta.clear();
        assert!(!open, "Escape must close per-plugin settings modal");
        assert!(modal_out.cancel_clicked);
    }

    #[test]
    fn render_plugin_panel_body_handles_generic_and_region_panels_with_semantics() {
        let generic_vm = PluginPanelViewModel {
            plugin_id: "org.photon.exif".to_owned(),
            panel_id: "exif_panel".to_owned(),
            description: "Inspect extended metadata and export reports.".to_owned(),
            has_options: true,
            actions: vec![
                PluginPanelActionView {
                    id: "analyze".to_owned(),
                    label: "Analyze".to_owned(),
                    icon: Some(Icon::Search),
                    primary: true,
                    enabled: true,
                },
                PluginPanelActionView {
                    id: "export".to_owned(),
                    label: "Export".to_owned(),
                    icon: Some(Icon::Export),
                    primary: false,
                    enabled: false,
                },
            ],
            active_job: Some(PluginJobProgress {
                stage: "Scanning".to_owned(),
                message: "50%".to_owned(),
                percent: Some(50.0),
            }),
            notice: Some(("Ready to inspect".to_owned(), InlineNoticeTone::Info)),
            kv_sections: vec![PluginKvSectionView {
                title: "Summary".to_owned(),
                rows: vec![
                    ("Camera".to_owned(), "Fujifilm X-T5".to_owned()),
                    ("ISO".to_owned(), "400".to_owned()),
                ],
            }],
            text_blocks: vec![PluginTextBlockView {
                title: "Raw Notes".to_owned(),
                text: "sRGB IEC61966-2.1".to_owned(),
                copyable: true,
            }],
            open_paths: vec!["/tmp/report.json".to_owned()],
            ..Default::default()
        };
        let mut generic_params = vec![PluginParamField::new(
            "deep_scan",
            "Deep Scan",
            PluginParamKind::Bool,
            "true",
        )];
        run_ui(|ui| {
            let mut sem = Vec::new();
            let out = render_plugin_panel_body(ui, &generic_vm, &mut generic_params, &mut sem);
            assert!(out.options_button_rect.is_some());
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-exif_panel-options" && s.enabled)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-exif_panel-settings" && s.enabled)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-exif_panel-action-analyze" && s.enabled)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-exif_panel-action-export" && !s.enabled)
            );
            assert!(sem.iter().any(|s| s.id == "plugin-exif_panel-copy-block-0"));
            assert!(sem.iter().any(|s| s.id == "plugin-exif_panel-open-path-0"));
        });

        let region_vm = PluginPanelViewModel {
            plugin_id: "org.photon.region".to_owned(),
            panel_id: "region_panel".to_owned(),
            has_options: true,
            region_tool: Some(PluginPanelRegionToolView {
                enabled: true,
                pointer_mode: false,
                can_arm: true,
                status_text: "Ready".to_owned(),
                source_title: "Original".to_owned(),
                source_meta: "ja · 94%".to_owned(),
                source_text: "こんにちは".to_owned(),
                source_placeholder: String::new(),
                target_title: "Translated".to_owned(),
                target_meta: "ja -> vi".to_owned(),
                target_text: "Xin chao".to_owned(),
                target_placeholder: String::new(),
                regions_title: "Regions".to_owned(),
                regions: vec![PluginRegionItemView {
                    id: "r1".to_owned(),
                    label: "#1 · 20x15%".to_owned(),
                    preview: "\"Xin chao\"".to_owned(),
                    selected: true,
                    visible: true,
                }],
                can_retry_selected: true,
                has_clearable_regions: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut region_params = vec![
            PluginParamField::new("target", "Target", PluginParamKind::Language, "vi")
                .with_options(["", "vi", "en", "ja"])
                .with_option_labels(BTreeMap::from([
                    ("".to_owned(), "-- None --".to_owned()),
                    ("vi".to_owned(), "Vietnamese".to_owned()),
                ]))
                .with_swap_with(Some("source".to_owned()), true),
            PluginParamField::new("hidden_opt", "Hidden", PluginParamKind::Bool, "false")
                .with_visible(false),
        ];
        run_ui(|ui| {
            let mut sem = Vec::new();
            let out = render_plugin_panel_body(ui, &region_vm, &mut region_params, &mut sem);
            assert!(out.options_button_rect.is_some());
            assert!(sem.iter().any(|s| s.id == "plugin-region_panel-options"));
            assert!(
                !sem.iter()
                    .any(|s| s.id == "plugin-param-org.photon.region-hidden_opt")
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-param-org.photon.region-target")
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-region_panel-tool-region" && s.selected && s.enabled)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-region_panel-tool-pointer" && !s.selected)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-region_panel-region-1" && s.selected)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-region_panel-region-vis-1" && s.selected)
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-region_panel-region-retry-1")
            );
            assert!(
                sem.iter()
                    .any(|s| s.id == "plugin-region_panel-region-delete-1")
            );
        });
    }

    #[test]
    fn context_menu_sections_hide_when_empty_and_partition_quick_vs_plugins_submenu() {
        let empty = build_plugin_context_menu_sections(&[]);
        assert!(empty.quick_actions.is_empty());
        assert!(empty.plugins_submenu.is_none());

        let only_quick = build_plugin_context_menu_sections(&[PluginContextMenuEntryView {
            id: "p:quick",
            label: "Quick OCR",
            shortcut: Some("T"),
            icon: Some(Icon::SelectRect),
            enabled: true,
            active: false,
            placement: PluginContextMenuPlacement::QuickAction,
            submenu: None,
        }]);
        assert_eq!(only_quick.quick_actions.len(), 1);
        assert!(only_quick.plugins_submenu.is_none());

        let both = build_plugin_context_menu_sections(&[
            PluginContextMenuEntryView {
                id: "p:quick",
                label: "Quick OCR",
                shortcut: Some("T"),
                icon: Some(Icon::SelectRect),
                enabled: true,
                active: true,
                placement: PluginContextMenuPlacement::QuickAction,
                submenu: None,
            },
            PluginContextMenuEntryView {
                id: "p:sub1",
                label: "Scan Full Page",
                shortcut: None,
                icon: None,
                enabled: true,
                active: false,
                placement: PluginContextMenuPlacement::PluginsSubmenu,
                submenu: None,
            },
            PluginContextMenuEntryView {
                id: "p:sub2",
                label: "Batch Export",
                shortcut: None,
                icon: None,
                enabled: false,
                active: false,
                placement: PluginContextMenuPlacement::PluginsSubmenu,
                submenu: Some("Extra"),
            },
        ]);
        assert_eq!(both.quick_actions.len(), 1);
        match both.plugins_submenu {
            Some(OwnedPopupMenuEntry::Submenu {
                id, label, items, ..
            }) => {
                assert_eq!(id, "ctx-plugins");
                assert_eq!(label, "Plugins");
                assert_eq!(items.len(), 3); // item + separator + grouped item
            }
            other => panic!("expected Plugins submenu, got {other:?}"),
        }
    }

    #[test]
    fn refresh_param_field_conditions_toggles_visibility_and_enabled_state() {
        let mut fields = vec![
            PluginParamField::new(
                "translate_provider",
                "Translator",
                PluginParamKind::Enum,
                "google",
            )
            .with_options(["google", "ai_server", "argos"]),
            PluginParamField::new(
                "translate_api_base",
                "AI Endpoint URL",
                PluginParamKind::Text,
                "http://localhost:11434/v1",
            )
            .with_visible_rule(Some(PluginParamRule {
                key: "translate_provider".to_owned(),
                equals: Some("ai_server".to_owned()),
                not_equals: None,
                one_of: Vec::new(),
            })),
            PluginParamField::new(
                "target_language",
                "Translate",
                PluginParamKind::Language,
                "none",
            ),
            PluginParamField::new(
                "show_translation_overlay",
                "Show Translations",
                PluginParamKind::Bool,
                "true",
            )
            .with_enabled_rule(Some(PluginParamRule {
                key: "target_language".to_owned(),
                equals: None,
                not_equals: Some("none".to_owned()),
                one_of: Vec::new(),
            })),
        ];

        refresh_param_field_conditions(&mut fields);
        assert!(!fields[1].visible);
        assert!(!fields[3].enabled);

        fields[0].value = "ai_server".to_owned();
        fields[2].value = "vi".to_owned();
        refresh_param_field_conditions(&mut fields);
        assert!(fields[1].visible);
        assert!(fields[3].enabled);
    }

    #[test]
    fn python_task_log_panel_renders_and_supports_vertical_height_persistence() {
        let ctx = Context::default();
        install_builtin_noto(&ctx);
        let log_height_id = Id::unique("photon_python_task_log_height");
        ctx.data_mut(|d| d.insert_temp(log_height_id, 220.0_f32));

        let log = PluginPythonTaskLogUi {
            title: "Installing Packages".to_owned(),
            lines: vec!["Collecting pillow...".to_owned()],
            active: true,
            finished_ok: None,
            summary: "Running pip".to_owned(),
        };
        let mut raw = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                let act = render_python_task_log_panel(ui, &log);
                assert_eq!(act, PythonTaskLogAction::None);
            },
        );
        raw.textures_delta.clear();
        let stored = ctx
            .data(|d| d.get_temp::<f32>(log_height_id))
            .unwrap_or(0.0);
        assert!((stored - 220.0).abs() < 0.01);
    }
}
