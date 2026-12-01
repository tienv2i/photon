//! Right-side **OCR & Translate** sidebar body rendered with L2 `comp-egui-kit` primitives
//! directly inside the shared `sidebar_panel` / `floating_panel` container (no nested card chrome).

use comp_egui_kit::{
    ButtonVariant, DesignTokens, Icon, InlineNoticeTone, PluginJobProgress, PluginParamField,
    PluginParamKind, PluginResultLine, SegmentOption, active_palette, button, inline_notice_banner,
    param_control, plugin_job_progress_row, plugin_result_card, section_heading,
    segmented_control_sized, setting_row, setting_toggle_row,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{ComboBox, RichText, TextEdit, Ui, Vec2};
use viewer_protocol::{
    RegionJobStatus, RegionOcrConfig, RegionToolKind, RegionToolState, TranslateLivePolicy,
    ViewerCommand, ViewerPluginCatalog, ViewerPluginParam, ViewerState,
};

use super::ViewerUiIntent;

/// Transient draft for staged OCR model / language / engine edits (`Apply` commits, `Reset` reverts).
#[derive(Debug, Clone, PartialEq)]
pub struct RegionDraft {
    pub translate_enabled: bool,
    pub ocr_model: String,
    pub source_language: String,
    pub target_language: String,
    pub preferred_plugin: String,
    pub show_ocr: bool,
    pub show_translation: bool,
    pub fit_text_to_box: bool,
    pub translate_live: TranslateLivePolicy,
}

pub struct RegionPanelCtx<'a> {
    pub state: &'a ViewerState,
    pub catalog: Option<&'a ViewerPluginCatalog>,
    pub draft: &'a mut Option<RegionDraft>,
    /// Plugin parameter values keyed by key.
    pub params: &'a mut std::collections::BTreeMap<String, serde_json::Value>,
    /// Effective OCR/Translate config (draft baseline + `ui_prefs` sync target).
    pub config: &'a RegionOcrConfig,
}

/// Render the OCR & Translate sidebar body and record semantic nodes for `debug action` automation.
pub fn render_region_panel(
    ui: &mut Ui,
    mut ctx: RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let original = ctx.draft.clone().unwrap_or_else(|| RegionDraft {
        translate_enabled: ctx.config.translate_enabled,
        ocr_model: ctx.config.ocr_model.clone(),
        source_language: ctx.config.source_language.clone(),
        target_language: ctx.config.target_language.clone(),
        preferred_plugin: ctx.config.preferred_plugin.clone(),
        show_ocr: ctx.state.region_show_ocr,
        show_translation: ctx.state.region_show_translation,
        fit_text_to_box: ctx.config.fit_text_to_box,
        translate_live: ctx.config.translate_live,
    });
    let mut next = original.clone();
    let mut dirty = false;
    let mut apply_now = false;

    render_ocr_section(ui, &ctx, &mut next, &mut dirty, intents, semantics);
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);
    render_translate_and_overlay_section(
        ui,
        &mut ctx,
        &original,
        &mut next,
        &mut dirty,
        &mut apply_now,
        intents,
        semantics,
    );
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);
    render_results_section(ui, &ctx, intents);
}

/// Primary OCR section: capture toggle button + OCR Model selector.
fn render_ocr_section(
    ui: &mut Ui,
    ctx: &RegionPanelCtx<'_>,
    next: &mut RegionDraft,
    dirty: &mut bool,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    section_heading(ui, "OCR");
    ui.add_space(4.0);

    let active_kind = active_tool_kind(ctx.state);
    let desired_kind = if next.translate_enabled {
        RegionToolKind::Both
    } else {
        RegionToolKind::Ocr
    };
    let ocr_supported = ctx.catalog.is_some_and(|c| {
        c.available_for(RegionToolKind::Ocr.operation()).is_some()
            || c.available_for(RegionToolKind::Both.operation()).is_some()
    });
    let capturing_armed = ctx.state.region_tool.is_capturing();
    let total_w = ui.available_width().max(120.0);

    let capture_seg = [SegmentOption {
        id: "btn-ocr-tool-ocr",
        label: if capturing_armed {
            "Capturing OCR Region…"
        } else {
            "Draw OCR Frame"
        },
        icon: Some(Icon::SelectRect),
        tooltip: if ocr_supported {
            "Toggle explicit capture lock · Drag on canvas draws OCR frame; hold Space or Middle-drag to pan"
        } else {
            "No installed plugin supports OCR"
        },
    }];
    let selected_idx = if capturing_armed { 0 } else { usize::MAX };
    let seg_out = ui
        .add_enabled_ui(ocr_supported, |ui| {
            segmented_control_sized(
                ui,
                &capture_seg,
                selected_idx,
                total_w,
                DesignTokens::CONTROL_HEIGHT,
            )
        })
        .inner;
    semantics.push(ViewportSemanticNode {
        id: "btn-ocr-tool-ocr".to_owned(),
        role: "button".to_owned(),
        label: "OCR region capture".to_owned(),
        rect: seg_out.item_rects.first().copied(),
        enabled: ocr_supported,
        selected: active_kind.is_some() && capturing_armed,
        visible: true,
        value: Some(
            if ocr_supported {
                "available"
            } else {
                "unsupported"
            }
            .to_owned(),
        ),
    });
    if seg_out.clicked_index == Some(0) && ocr_supported {
        push_tool_toggle(desired_kind, capturing_armed, intents);
    }

    ui.add_space(4.0);
    ui.label(
        RichText::new("Drag on canvas to capture text · Hold Space or Middle-drag to pan.")
            .size(DesignTokens::TEXT_CAPTION)
            .color(pal.text_muted),
    );
    ui.add_space(4.0);

    let model_options = collect_ocr_model_options(ctx.catalog, &next.preferred_plugin);
    let selected_model_label = if next.ocr_model.is_empty() {
        "Auto (Default)".to_owned()
    } else {
        next.ocr_model.clone()
    };
    setting_row(ui, "OCR Model", |ui, ctrl_w| {
        ComboBox::from_id_salt("ocr-model-select")
            .width(ctrl_w)
            .selected_text(selected_model_label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(next.ocr_model.is_empty(), "Auto (Default)")
                    .clicked()
                {
                    next.ocr_model.clear();
                    *dirty = true;
                }
                for opt in &model_options {
                    if ui.selectable_label(next.ocr_model == *opt, opt).clicked() {
                        next.ocr_model = opt.clone();
                        *dirty = true;
                    }
                }
            });
    });

    match ctx.catalog {
        None => {
            ui.add_space(2.0);
            ui.label(
                RichText::new("Plugins are discovered on first use.")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        }
        Some(catalog) if catalog.plugins.is_empty() => {
            ui.add_space(4.0);
            inline_notice_banner(
                ui,
                "No OCR/Translate plugin installed. Set PHOTON_PLUGIN_DIRS or install one under ~/.local/share/photon/plugins.",
                InlineNoticeTone::Info,
            );
        }
        Some(catalog) => {
            if !catalog.rejected.is_empty() {
                ui.add_space(4.0);
                inline_notice_banner(
                    ui,
                    &format!(
                        "{} rejected plugin(s): {}",
                        catalog.rejected.len(),
                        catalog.rejected[0].message
                    ),
                    InlineNoticeTone::Danger,
                );
            }
        }
    }
}

fn collect_ocr_model_options(
    catalog: Option<&ViewerPluginCatalog>,
    preferred_plugin: &str,
) -> Vec<String> {
    let Some(catalog) = catalog else {
        return Vec::new();
    };
    let plugin = catalog
        .plugins
        .iter()
        .find(|p| p.available && p.id == preferred_plugin)
        .or_else(|| {
            catalog
                .plugins
                .iter()
                .find(|p| p.available && p.supports(viewer_protocol::ViewerRegionOperation::Ocr))
        })
        .or_else(|| catalog.plugins.iter().find(|p| p.available));
    let Some(plugin) = plugin else {
        return Vec::new();
    };
    plugin
        .params
        .iter()
        .find(|p| matches!(p.key.as_str(), "model" | "ocr_model"))
        .map(|p| p.options.clone())
        .unwrap_or_default()
}

fn active_tool_kind(state: &ViewerState) -> Option<RegionToolKind> {
    match &state.region_tool {
        RegionToolState::Inactive => None,
        RegionToolState::Armed { tool }
        | RegionToolState::Dragging { tool, .. }
        | RegionToolState::Pending { tool, .. } => Some(*tool),
        RegionToolState::ShowingResult { .. } | RegionToolState::Error { .. } => {
            Some(state.region_tool_kind)
        }
    }
}

fn push_tool_toggle(kind: RegionToolKind, selected: bool, intents: &mut Vec<ViewerUiIntent>) {
    let cmd = if selected {
        ViewerCommand::SetRegionTool { tool: None }
    } else {
        ViewerCommand::SetRegionTool { tool: Some(kind) }
    };
    intents.push(ViewerUiIntent::Domain(cmd));
    intents.push(ViewerUiIntent::RegionToolToggled(selected));
    if selected {
        intents.push(ViewerUiIntent::Domain(ViewerCommand::ClearRegionResult));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_translate_and_overlay_section(
    ui: &mut Ui,
    ctx: &mut RegionPanelCtx<'_>,
    original: &RegionDraft,
    next: &mut RegionDraft,
    dirty: &mut bool,
    apply_now: &mut bool,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    section_heading(ui, "Translate");
    ui.add_space(4.0);

    let translate_toggle_resp = ui
        .push_id("ocr-toggle-translate", |ui| {
            setting_toggle_row(ui, "Translate OCR text", &mut next.translate_enabled, "")
        })
        .inner;
    semantics.push(ViewportSemanticNode {
        id: "toggle-ocr-translate".to_owned(),
        role: "switch".to_owned(),
        label: "Translate OCR text".to_owned(),
        rect: Some(translate_toggle_resp.rect),
        enabled: ui.is_enabled(),
        selected: next.translate_enabled,
        visible: true,
        value: Some(if next.translate_enabled { "on" } else { "off" }.to_owned()),
    });
    if translate_toggle_resp.changed() {
        *dirty = true;
        *apply_now = true;
        if ctx.state.region_tool.is_capturing() {
            let next_tool = if next.translate_enabled {
                RegionToolKind::Both
            } else {
                RegionToolKind::Ocr
            };
            intents.push(ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: Some(next_tool),
            }));
        }
    }

    ui.add_enabled_ui(next.translate_enabled, |ui| {
        setting_row(ui, "Source", |ui, ctrl_w| {
            if ui
                .add_sized(
                    Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                    TextEdit::singleline(&mut next.source_language).hint_text("auto"),
                )
                .changed()
            {
                *dirty = true;
            }
        });
        setting_row(ui, "Dest", |ui, ctrl_w| {
            if ui
                .add_sized(
                    Vec2::new(ctrl_w, DesignTokens::CONTROL_HEIGHT),
                    TextEdit::singleline(&mut next.target_language).hint_text("vi / en"),
                )
                .changed()
            {
                *dirty = true;
            }
        });

        let selected_label = if next.preferred_plugin.is_empty() {
            "Auto (First compatible)".to_owned()
        } else {
            ctx.catalog
                .and_then(|cat| cat.plugins.iter().find(|p| p.id == next.preferred_plugin))
                .map(|p| format!("{} ({})", p.name, p.version))
                .unwrap_or_else(|| next.preferred_plugin.clone())
        };
        setting_row(ui, "Engine", |ui, ctrl_w| {
            ComboBox::from_id_salt("ocr-engine-select")
                .width(ctrl_w)
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            next.preferred_plugin.is_empty(),
                            "Auto (First compatible)",
                        )
                        .clicked()
                    {
                        next.preferred_plugin.clear();
                        *dirty = true;
                    }
                    if let Some(catalog) = ctx.catalog {
                        for plugin in &catalog.plugins {
                            let label = if plugin.available {
                                format!("{} ({})", plugin.name, plugin.version)
                            } else {
                                format!("{} (unavailable)", plugin.name)
                            };
                            ui.add_enabled_ui(plugin.available, |ui| {
                                if ui
                                    .selectable_label(next.preferred_plugin == plugin.id, label)
                                    .clicked()
                                {
                                    next.preferred_plugin = plugin.id.clone();
                                    *dirty = true;
                                }
                            });
                        }
                    }
                });
        });

        setting_row(ui, "Live", |ui, ctrl_w| {
            const LIVE_POLICIES: [TranslateLivePolicy; 3] = [
                TranslateLivePolicy::Auto,
                TranslateLivePolicy::Always,
                TranslateLivePolicy::Never,
            ];
            let opts = [
                SegmentOption {
                    id: "ocr-live-auto",
                    label: "Auto",
                    icon: None,
                    tooltip: "Translate live when model is warm",
                },
                SegmentOption {
                    id: "ocr-live-always",
                    label: "Always",
                    icon: None,
                    tooltip: "Always run live translation preview",
                },
                SegmentOption {
                    id: "ocr-live-off",
                    label: "Off",
                    icon: None,
                    tooltip: "Translate only on mouse release",
                },
            ];
            let cur_idx = LIVE_POLICIES
                .iter()
                .position(|p| *p == next.translate_live)
                .unwrap_or(0);
            let out =
                segmented_control_sized(ui, &opts, cur_idx, ctrl_w, DesignTokens::CONTROL_HEIGHT);
            if let Some(idx) = out.clicked_index {
                next.translate_live = LIVE_POLICIES[idx];
                *dirty = true;
            }
        });
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);
    section_heading(ui, "Overlay");
    ui.add_space(4.0);

    // Unified covering-overlay visibility toggle (syncs both OCR mask & translation text).
    let mut show_overlay = ctx.state.region_show_ocr || ctx.state.region_show_translation;
    if ui
        .push_id("ocr-toggle-show-overlay", |ui| {
            setting_toggle_row(ui, "Show overlay", &mut show_overlay, "")
        })
        .inner
        .changed()
    {
        intents.push(ViewerUiIntent::ToggleRegionOverlay {
            ocr: Some(show_overlay),
            translation: Some(show_overlay),
        });
    }
    let mut fit = next.fit_text_to_box;
    if ui
        .push_id("ocr-toggle-fit-text", |ui| {
            setting_toggle_row(ui, "Fit text to box", &mut fit, "")
        })
        .inner
        .changed()
    {
        next.fit_text_to_box = fit;
        *dirty = true;
        *apply_now = true;
    }

    if *apply_now {
        let cfg = RegionOcrConfig {
            translate_enabled: next.translate_enabled,
            ocr_model: next.ocr_model.clone(),
            source_language: next.source_language.clone(),
            target_language: next.target_language.clone(),
            preferred_plugin: next.preferred_plugin.clone(),
            translate_live: next.translate_live,
            show_ocr_overlay: next.show_ocr,
            show_translation_overlay: next.show_translation,
            fit_text_to_box: next.fit_text_to_box,
            ..ctx.config.clone()
        };
        intents.push(ViewerUiIntent::ApplyRegionOptions(cfg.sanitized()));
        *ctx.draft = None;
    } else if *dirty {
        *ctx.draft = Some(next.clone());
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let can_apply = ctx.draft.is_some() && next != original;
        if button(
            ui,
            "Apply",
            Some(Icon::Check),
            ButtonVariant::Primary,
            can_apply,
        )
        .clicked()
        {
            let cfg = RegionOcrConfig {
                translate_enabled: next.translate_enabled,
                ocr_model: next.ocr_model.clone(),
                source_language: next.source_language.clone(),
                target_language: next.target_language.clone(),
                preferred_plugin: next.preferred_plugin.clone(),
                translate_live: next.translate_live,
                show_ocr_overlay: next.show_ocr,
                show_translation_overlay: next.show_translation,
                fit_text_to_box: next.fit_text_to_box,
                ..ctx.config.clone()
            };
            intents.push(ViewerUiIntent::ApplyRegionOptions(cfg.sanitized()));
            *ctx.draft = None;
        }
        if button(
            ui,
            "Reset",
            None,
            ButtonVariant::Secondary,
            ctx.draft.is_some(),
        )
        .clicked()
        {
            *ctx.draft = None;
        }
    });

    // Manifest-driven parameter rows for the active / preferred plugin (excluding `model`/`ocr_model` already above).
    if let Some(catalog) = ctx.catalog {
        let plugin = catalog
            .plugins
            .iter()
            .find(|p| p.available && p.id == next.preferred_plugin)
            .or_else(|| catalog.plugins.iter().find(|p| p.available));
        if let Some(plugin) = plugin {
            let extra_params: Vec<&ViewerPluginParam> = plugin
                .params
                .iter()
                .filter(|p| !matches!(p.key.as_str(), "model" | "ocr_model"))
                .collect();
            if !extra_params.is_empty() {
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                section_heading(ui, "Plugin Parameters");
                ui.add_space(2.0);
                for param in extra_params {
                    render_param(ui, &plugin.id, param, ctx.params);
                }
            }
        }
    }
}

fn render_param(
    ui: &mut Ui,
    plugin_id: &str,
    param: &ViewerPluginParam,
    params: &mut std::collections::BTreeMap<String, serde_json::Value>,
) {
    let current = params
        .get(&param.key)
        .cloned()
        .or_else(|| param.default.clone())
        .unwrap_or(serde_json::Value::Null);
    let kind = PluginParamKind::from_protocol(&param.kind);
    let value = match kind {
        PluginParamKind::Bool => {
            if current.as_bool().unwrap_or(false) {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        PluginParamKind::Int => current.as_i64().unwrap_or(0).to_string(),
        PluginParamKind::Float => current.as_f64().unwrap_or(0.0).to_string(),
        _ => current.as_str().unwrap_or_default().to_owned(),
    };
    let mut field = PluginParamField::new(&param.key, &param.label, kind, value)
        .with_options(param.options.iter().cloned());
    if param_control(ui, plugin_id, &mut field) {
        params.insert(param.key.clone(), field.json_value());
    }
}

fn render_results_section(
    ui: &mut Ui,
    ctx: &RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
) {
    section_heading(ui, "Results");
    ui.add_space(4.0);

    match &ctx.state.region_job {
        Some(RegionJobStatus::Running {
            stage,
            message,
            percent,
        }) => {
            let progress = PluginJobProgress {
                stage: stage.clone(),
                message: message.clone(),
                percent: *percent,
            };
            let out = plugin_job_progress_row(ui, &progress, true);
            if out.cancel_clicked {
                intents.push(ViewerUiIntent::Domain(ViewerCommand::CancelRegionJob {
                    job_id: None,
                }));
            }
        }
        Some(RegionJobStatus::Queued) => {
            let progress = PluginJobProgress {
                stage: "queued".to_owned(),
                message: "Waiting for the plugin".to_owned(),
                percent: None,
            };
            let out = plugin_job_progress_row(ui, &progress, true);
            if out.cancel_clicked {
                intents.push(ViewerUiIntent::Domain(ViewerCommand::CancelRegionJob {
                    job_id: None,
                }));
            }
        }
        Some(RegionJobStatus::Failed { code, message }) => {
            inline_notice_banner(ui, &format!("{code}: {message}"), InlineNoticeTone::Danger);
        }
        _ => {}
    }

    let Some(result) = &ctx.state.region_result else {
        if !matches!(
            ctx.state.region_job,
            Some(RegionJobStatus::Running { .. } | RegionJobStatus::Queued)
        ) {
            ui.label(
                RichText::new("Drag a region on the image after picking a tool.")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(active_palette(ui.ctx()).text_muted),
            );
        }
        return;
    };

    let mut lines: Vec<PluginResultLine> = result
        .ocr_blocks
        .iter()
        .enumerate()
        .map(|(idx, block)| PluginResultLine {
            text: format!("{}. {}", idx + 1, block.text),
            detail: format!(
                "conf {:.0}%{}",
                block.confidence * 100.0,
                block
                    .language
                    .as_ref()
                    .map(|l| format!(" · {l}"))
                    .unwrap_or_default()
            ),
            error: false,
        })
        .collect();
    for seg in &result.translations {
        lines.push(PluginResultLine {
            text: seg.translated_text.clone(),
            detail: format!(
                "{} → {}{}",
                if seg.source_language.is_empty() {
                    "auto"
                } else {
                    &seg.source_language
                },
                if seg.target_language.is_empty() {
                    "?"
                } else {
                    &seg.target_language
                },
                if ctx.state.region_show_translation {
                    ""
                } else {
                    " · hidden"
                }
            ),
            error: false,
        });
    }
    let title = format!(
        "{} · {} line(s)",
        viewer_protocol::plugin::operation_label(result.operation),
        lines.len()
    );
    let out = plugin_result_card(ui, &title, &lines, true);
    if out.copy_clicked {
        intents.push(ViewerUiIntent::CopyRegionText);
    }
    if out.clear_clicked {
        intents.push(ViewerUiIntent::Domain(ViewerCommand::ClearRegionResult));
    }
    if out.retry_clicked {
        intents.push(ViewerUiIntent::RetryRegionJob);
    }
    if out.show_clicked {
        intents.push(ViewerUiIntent::ToggleRegionOverlay {
            ocr: Some(true),
            translation: Some(true),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2, Rect, ScrollArea, Vec2};
    use viewer_protocol::ViewerRegionOperation;

    fn run_panel(state: &ViewerState, catalog: Option<ViewerPluginCatalog>) -> Vec<ViewerUiIntent> {
        run_panel_with_config(state, catalog, RegionOcrConfig::default())
    }

    fn run_panel_with_config(
        state: &ViewerState,
        catalog: Option<ViewerPluginCatalog>,
        config: RegionOcrConfig,
    ) -> Vec<ViewerUiIntent> {
        let ctx = Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 900.0))),
            ..Default::default()
        };
        let mut intents = Vec::new();
        let mut draft = None;
        let mut params = std::collections::BTreeMap::new();
        let mut semantics = SemanticCollector::new();
        let mut output = ctx.run_ui(raw, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                render_region_panel(
                    ui,
                    RegionPanelCtx {
                        state,
                        catalog: catalog.as_ref(),
                        draft: &mut draft,
                        params: &mut params,
                        config: &config,
                    },
                    &mut intents,
                    &mut semantics,
                );
            });
        });
        output.textures_delta.clear();
        intents
    }

    #[test]
    fn panel_renders_all_three_sections_without_intents() {
        let state = ViewerState::default();
        let intents = run_panel(&state, None);
        assert!(intents.is_empty(), "idle panel must not emit commands");
    }

    #[test]
    fn panel_renders_running_progress_and_result() {
        let state = ViewerState {
            region_job: Some(RegionJobStatus::Running {
                stage: "recognizing".to_owned(),
                message: "Recognizing text".to_owned(),
                percent: Some(55.0),
            }),
            ..ViewerState::default()
        };
        let intents = run_panel(&state, None);
        assert!(intents.is_empty());
    }

    fn pump(
        ctx: &egui::Context,
        state: &ViewerState,
        catalog: Option<&ViewerPluginCatalog>,
        semantics: &mut SemanticCollector,
        intents: &mut Vec<ViewerUiIntent>,
        draft: &mut Option<RegionDraft>,
        params: &mut std::collections::BTreeMap<String, serde_json::Value>,
    ) {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 900.0))),
            ..Default::default()
        };
        let config = RegionOcrConfig::default();
        let mut output = ctx.run_ui(raw, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                render_region_panel(
                    ui,
                    RegionPanelCtx {
                        state,
                        catalog,
                        draft,
                        params,
                        config: &config,
                    },
                    intents,
                    semantics,
                );
            });
        });
        output.textures_delta.clear();
    }

    fn click_node(
        ctx: &egui::Context,
        state: &ViewerState,
        catalog: Option<&ViewerPluginCatalog>,
        node_id: &str,
    ) -> Vec<ViewerUiIntent> {
        let mut semantics = SemanticCollector::new();
        let mut intents = Vec::new();
        let mut draft = None;
        let mut params = std::collections::BTreeMap::new();
        pump(
            ctx,
            state,
            catalog,
            &mut semantics,
            &mut intents,
            &mut draft,
            &mut params,
        );
        let rect = semantics
            .nodes()
            .iter()
            .find(|n| n.id == node_id)
            .unwrap_or_else(|| panic!("missing node {node_id}"))
            .rect
            .expect("node has a rect");
        let pos = rect.center();
        for events in [
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ] {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 900.0))),
                events,
                ..Default::default()
            };
            let config = RegionOcrConfig::default();
            let mut output = ctx.run_ui(raw, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    render_region_panel(
                        ui,
                        RegionPanelCtx {
                            state,
                            catalog,
                            draft: &mut draft,
                            params: &mut params,
                            config: &config,
                        },
                        &mut intents,
                        &mut semantics,
                    );
                });
            });
            output.textures_delta.clear();
        }
        intents
    }

    #[test]
    fn tracked_panel_publishes_tool_nodes_for_automation() {
        let ctx = Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let state = ViewerState {
            region_tool: RegionToolState::Armed {
                tool: RegionToolKind::Ocr,
            },
            ..ViewerState::default()
        };
        let mut semantics = SemanticCollector::new();
        let mut intents = Vec::new();
        let mut draft = None;
        let mut params = std::collections::BTreeMap::new();
        pump(
            &ctx,
            &state,
            None,
            &mut semantics,
            &mut intents,
            &mut draft,
            &mut params,
        );
        let ids: Vec<&str> = semantics.nodes().iter().map(|n| n.id.as_str()).collect();
        for expected in ["btn-ocr-tool-ocr", "toggle-ocr-translate"] {
            assert!(
                ids.contains(&expected),
                "missing semantic node {expected}: {ids:?}"
            );
        }
        let ocr_node = semantics
            .nodes()
            .iter()
            .find(|n| n.id == "btn-ocr-tool-ocr")
            .unwrap();
        assert!(ocr_node.selected, "armed OCR tool must report selected");
        // No catalog yet: capture button is disabled but still hit-testable.
        assert!(!ocr_node.enabled);
        let translate_node = semantics
            .nodes()
            .iter()
            .find(|n| n.id == "toggle-ocr-translate")
            .unwrap();
        assert!(!translate_node.selected, "translate defaults to off");
        assert!(intents.is_empty(), "rendering must not emit commands");
    }

    #[test]
    fn clicking_ocr_capture_and_translate_toggle_follow_command_path() {
        let ctx = Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let mut catalog = ViewerPluginCatalog::default();
        catalog.plugins.push(viewer_protocol::ViewerPluginSummary {
            id: "org.photon.fixture.ocr-translate".to_owned(),
            name: "Fixture".to_owned(),
            version: "0.1.0".to_owned(),
            available: true,
            missing_capabilities: Vec::new(),
            hooks: vec!["viewer.image_region_action.v1".to_owned()],
            operations: vec![
                ViewerRegionOperation::Ocr,
                ViewerRegionOperation::Translate,
                ViewerRegionOperation::OcrTranslate,
            ],
            params: Vec::new(),
        });
        let state = ViewerState::default();
        let intents = click_node(&ctx, &state, Some(&catalog), "btn-ocr-tool-ocr");
        assert_eq!(intents.len(), 2, "got {intents:?}");
        assert_eq!(
            intents[0],
            ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: Some(RegionToolKind::Ocr)
            })
        );
        assert_eq!(intents[1], ViewerUiIntent::RegionToolToggled(false));
        // Clicking the armed capture button again disarms + clears the previous result.
        let armed = ViewerState {
            region_tool: RegionToolState::Armed {
                tool: RegionToolKind::Ocr,
            },
            ..ViewerState::default()
        };
        let intents = click_node(&ctx, &armed, Some(&catalog), "btn-ocr-tool-ocr");
        assert_eq!(intents.len(), 3, "got {intents:?}");
        assert_eq!(
            intents[0],
            ViewerUiIntent::Domain(ViewerCommand::SetRegionTool { tool: None })
        );
        assert_eq!(intents[1], ViewerUiIntent::RegionToolToggled(true));
        assert_eq!(
            intents[2],
            ViewerUiIntent::Domain(ViewerCommand::ClearRegionResult)
        );
        // Clicking Translate toggle updates config and switches armed tool to Both.
        let intents = click_node(&ctx, &armed, Some(&catalog), "toggle-ocr-translate");
        assert!(
            intents.contains(&ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: Some(RegionToolKind::Both)
            }))
        );
        assert!(intents.iter().any(|i| matches!(
            i,
            ViewerUiIntent::ApplyRegionOptions(cfg) if cfg.translate_enabled
        )));
    }
}
