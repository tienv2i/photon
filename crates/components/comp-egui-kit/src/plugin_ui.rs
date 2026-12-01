//! Declarative plugin UI primitives shared by every Photon application that hosts
//! out-of-process plugins (`comp-egui-kit`, L2 — no `fw-*`/L3 dependency).
//!
//! The widgets here are pure renderers: they take already-decoded manifest data and
//! parameter values, draw them with the shared Studio design tokens, and return the
//! edits as plain Rust values. All plugin process/registry logic stays in the host.

use egui::{Align, Id, Layout, RichText, TextEdit, Ui, Vec2};

use crate::theme::{DesignTokens, active_palette};
use crate::widgets::{
    ButtonVariant, SegmentOption, button, segmented_control_sized, setting_row, setting_toggle_row,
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

/// One declarative parameter row.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginParamField {
    pub key: String,
    pub label: String,
    pub kind: PluginParamKind,
    pub options: Vec<String>,
    /// Current draft value as a string (`"true"`, `"2"`, `"vi"`, `"#RRGGBB"`).
    pub value: String,
}

impl PluginParamField {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        kind: PluginParamKind,
        value: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind,
            options: Vec::new(),
            value: value.into(),
        }
    }

    pub fn with_options<I, S>(mut self, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.options = options.into_iter().map(Into::into).collect();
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

/// Stable identifier for one parameter control (`plugin-param-<key>`).
pub fn param_widget_id(plugin_id: &str, key: &str) -> Id {
    Id::unique(("plugin-param", plugin_id, key))
}

/// Render one parameter row. Returns `true` when the draft value changed.
pub fn param_control(ui: &mut Ui, plugin_id: &str, field: &mut PluginParamField) -> bool {
    let id = param_widget_id(plugin_id, &field.key);
    ui.push_id(id, |ui| match field.kind {
        PluginParamKind::Bool => {
            let mut checked = field.value == "true";
            setting_toggle_row(ui, &field.label, &mut checked, "");
            let changed = checked != (field.value == "true");
            if changed {
                field.value = if checked { "true" } else { "false" }.to_owned();
            }
            changed
        }
        PluginParamKind::Enum | PluginParamKind::Language => render_choice_row(ui, field),
        PluginParamKind::Int | PluginParamKind::Float => {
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
            changed
        }
        PluginParamKind::Color | PluginParamKind::Text | PluginParamKind::Path => {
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
            changed
        }
    })
    .inner
}

fn render_choice_row(ui: &mut Ui, field: &mut PluginParamField) -> bool {
    let mut changed = false;
    let options = field.options.clone();
    let current = options
        .iter()
        .position(|option| *option == field.value)
        .unwrap_or(0);
    setting_row(ui, &field.label, |ui, width| {
        if options.len() <= 3 && !options.is_empty() {
            let segments: Vec<SegmentOption<'_>> = options
                .iter()
                .map(|option| SegmentOption {
                    id: option.as_str(),
                    label: option.as_str(),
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
            egui::ComboBox::from_id_salt(("plugin-choice", &field.key))
                .selected_text(field.value.clone())
                .width(width)
                .show_ui(ui, |ui| {
                    for option in &options {
                        let selected = *option == field.value;
                        if ui.selectable_label(selected, option).clicked() {
                            field.value = option.clone();
                            changed = true;
                        }
                    }
                });
        }
    });
    changed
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
}
