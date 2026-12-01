//! Declarative plugin UI primitives shared by every Photon application that hosts
//! out-of-process plugins (`comp-egui-kit`, L2 — no `fw-*`/L3 dependency).
//!
//! The widgets here are pure renderers: they take already-decoded manifest data and
//! parameter values, draw them with the shared Studio design tokens, and return the
//! edits as plain Rust values. All plugin process/registry logic stays in the host.

use egui::{
    Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, Pos2, Rect, RichText, Sense,
    Stroke, TextEdit, Ui, Vec2, Window,
};

use crate::dialogs::{DialogAction, DialogFooterSpec, dialog_footer};
use crate::format_bytes;
use crate::icons::Icon;
use crate::theme::{DesignTokens, active_palette};
use crate::widgets::{
    ButtonVariant, InlineNoticeTone, SegmentOption, button, inline_notice_banner, section_heading,
    segmented_control_sized, setting_row, setting_toggle_row, toggle_switch, truncated_label,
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
    /// Manifest default serialized as a string (used by `Restore Default`).
    pub default_value: String,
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
            default_value: value.clone(),
            value,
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
}

/// Level-2 blocking modal (`Order::Tooltip`) for per-plugin AI model downloads & options.
/// Uses a fixed `id_salt`, supports `Escape` close, and `Restore Default --- OK | Cancel | Apply`.
pub fn plugin_settings_dialog(
    ctx: &egui::Context,
    open: &mut bool,
    plugin: &PluginManagementEntry,
    draft_params: &mut [PluginParamField],
    is_dirty: bool,
) -> PluginSettingsModalOutcome {
    let mut outcome = PluginSettingsModalOutcome::default();
    if !*open {
        return outcome;
    }

    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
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
    let width = (viewport.width() - margin * 2.0).clamp(320.0, 520.0);
    let fixed_h = (viewport.height() - margin * 2.0).clamp(240.0, 480.0);
    let init_pos = Pos2::new(
        (viewport.center().x - width * 0.5).max(viewport.left() + margin),
        (viewport.center().y - fixed_h * 0.5).max(viewport.top() + margin),
    );
    let mut win_open = *open;
    let mut close_from_footer = false;
    let footer_spec = DialogFooterSpec::restore_ok_cancel_apply(is_dirty);

    Window::new(format!("{} Settings", plugin.name))
        .id(Id::unique("photon_plugin_detail_settings_win"))
        .order(Order::Tooltip)
        .open(&mut win_open)
        .collapsible(false)
        .resizable(false)
        .constrain_to(viewport.shrink(margin))
        .default_pos(init_pos)
        .fixed_size(Vec2::new(width, fixed_h))
        .frame(frame)
        .show(ctx, |ui| {
            let body_h = (ui.available_height() - DesignTokens::CONTROL_HEIGHT - 16.0).max(80.0);
            egui::ScrollArea::vertical()
                .id_salt("photon_plugin_detail_scroll")
                .max_height(body_h)
                .show(ui, |ui| {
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

                    if !plugin.models.is_empty() {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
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

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    section_heading(ui, "Options");
                    ui.add_space(4.0);
                    if draft_params.is_empty() {
                        ui.label(
                            RichText::new("This plugin has no additional configurable options.")
                                .size(DesignTokens::TEXT_CAPTION)
                                .color(pal.text_muted),
                        );
                    } else {
                        for field in draft_params.iter_mut() {
                            param_control(ui, &plugin.id, field);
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
        });

    *open = win_open && !close_from_footer;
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
}

#[derive(Debug, Clone, Default)]
struct PluginModalSessionState {
    open_plugin_id: Option<String>,
    pending_open_plugin_id: Option<String>,
    draft_params: Vec<PluginParamField>,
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
    }

    if let Some(pid) = sess.open_plugin_id.clone() {
        if let Some(entry) = plugins.iter().find(|p| p.id == pid) {
            let mut open = true;
            let is_dirty = sess.draft_params != entry.params;
            let modal_out =
                plugin_settings_dialog(ctx, &mut open, entry, &mut sess.draft_params, is_dirty);
            if modal_out.restore_default_clicked {
                for field in &mut sess.draft_params {
                    field.value = field.default_value.clone();
                }
            }
            if modal_out.apply_clicked || modal_out.ok_clicked {
                let pairs = sess
                    .draft_params
                    .iter()
                    .map(|f| (f.key.clone(), f.json_value()))
                    .collect();
                out.save_plugin_params = Some((pid.clone(), pairs));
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
            if !open || modal_out.cancel_clicked || modal_out.ok_clicked {
                sess.open_plugin_id = None;
                sess.draft_params.clear();
            }
        } else {
            sess.open_plugin_id = None;
            sess.draft_params.clear();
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
        }
        if let Some(pid) = tab_out.open_plugin_settings
            && let Some(entry) = plugins.iter().find(|p| p.id == pid)
        {
            sess.open_plugin_id = Some(pid);
            sess.draft_params = entry.params.clone();
        }
        d.insert_temp(sess_id, sess);
    });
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
                modal_out =
                    plugin_settings_dialog(ui.ctx(), &mut open, &entries[0], &mut draft, false);
            },
        );
        raw.textures_delta.clear();
        assert!(!open, "Escape must close per-plugin settings modal");
        assert!(modal_out.cancel_clicked);
    }
}
