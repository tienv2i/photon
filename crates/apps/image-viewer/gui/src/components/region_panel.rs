//! Right-side **OCR & Translate** sidebar: three independent cards (Tools, Tool Options,
//! Results) rendered with L2 `comp-egui-kit` primitives.
//!
//! Card / Dashboard rules: every card is its own `Frame` with `>= 8pt` gutters on the shared
//! `bg_app` background; no toolbar button is added — the panel is opened from the `View` menu.

use comp_egui_kit::{
    DesignTokens, PluginAvailabilityBadge, PluginCatalogEntry, PluginJobProgress, PluginResultLine,
    active_palette, plugin_catalog_row, plugin_job_progress_row, plugin_result_card,
    section_heading,
};
use comp_egui_viewport::SemanticCollector;
use egui::{Frame, Margin, RichText, ScrollArea, Ui};
use viewer_protocol::{
    RegionJobStatus, RegionOcrConfig, RegionToolKind, RegionToolState, TranslateLivePolicy,
    ViewerCommand, ViewerPluginCatalog, ViewerPluginParam, ViewerRegionOperation, ViewerState,
};

use super::ViewerUiIntent;

/// Spacing between sidebar cards (plan: gutter `>= 8pt`).
pub const CARD_GUTTER_PT: f32 = 8.0;

/// Tool selector order (OCR only, Translate only, or the chained OCR→Translate job).
const TOOL_KINDS: [RegionToolKind; 3] = [
    RegionToolKind::Ocr,
    RegionToolKind::Translate,
    RegionToolKind::Both,
];

/// Transient draft for staged language/engine edits (`Apply` commits, `Reset` reverts).
#[derive(Debug, Clone, PartialEq)]
pub struct RegionDraft {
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
    /// Plugin parameter values keyed by plugin id → key.
    pub params: &'a mut std::collections::BTreeMap<String, serde_json::Value>,
    /// Effective OCR/Translate config (draft baseline + `ui_prefs` sync target).
    pub config: &'a RegionOcrConfig,
}

/// Render the whole panel body (call inside the sidebar scroll view).
pub fn render_region_panel(
    ui: &mut Ui,
    mut ctx: RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
) {
    render_tools_card(ui, &ctx, intents);
    ui.add_space(CARD_GUTTER_PT);
    render_options_card(ui, &mut ctx, intents);
    ui.add_space(CARD_GUTTER_PT);
    render_results_card(ui, &ctx, intents);
}

fn card(ui: &mut Ui, id: &str, body: impl FnOnce(&mut Ui)) {
    let pal = active_palette(ui.ctx());
    Frame::new()
        .fill(pal.bg_surface)
        .stroke(egui::Stroke::new(1.0, pal.border))
        .corner_radius(DesignTokens::RADIUS_MD)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.push_id(id, body);
        });
}

/// Render the whole panel and record semantic nodes for `debug action` automation.
pub fn render_region_panel_tracked(
    ui: &mut Ui,
    mut ctx: RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    render_tools_card_tracked(ui, &ctx, intents, semantics);
    ui.add_space(CARD_GUTTER_PT);
    render_options_card(ui, &mut ctx, intents);
    ui.add_space(CARD_GUTTER_PT);
    render_results_card(ui, &ctx, intents);
}

/// Tool buttons share the `btn-ocr-tool-*` ids used by the automation scripts.
fn render_tools_card_tracked(
    ui: &mut Ui,
    ctx: &RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    card(ui, "ocr-card-tools", |ui| {
        section_heading(ui, "OCR & Translate");
        ui.add_space(4.0);
        let active_kind = active_tool_kind(ctx.state);
        for kind in TOOL_KINDS {
            let supported = ctx
                .catalog
                .map(|c| c.available_for(kind.operation()).is_some())
                .unwrap_or(false);
            let selected = active_kind == Some(kind);
            let resp = ui
                .push_id(format!("btn-ocr-tool-{}", kind_slug(kind)), |ui| {
                    let btn = egui::Button::new(RichText::new(kind.label()).strong())
                        .selected(selected)
                        .min_size(egui::vec2(ui.available_width(), 0.0));
                    ui.add_enabled(supported, btn)
                })
                .inner;
            semantics.record_response(
                format!("btn-ocr-tool-{}", kind_slug(kind)),
                "radio",
                format!("{} region tool", kind.label()),
                &resp,
                selected,
                Some(
                    if supported {
                        "available"
                    } else {
                        "unsupported"
                    }
                    .to_owned(),
                ),
            );
            if resp.clicked() {
                push_tool_toggle(kind, selected, intents);
            }
            if !supported {
                resp.on_hover_text("No installed plugin supports this operation");
            }
        }
        render_catalog(ui, ctx.catalog);
    });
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

fn render_catalog(ui: &mut Ui, catalog: Option<&ViewerPluginCatalog>) {
    match catalog {
        None => {
            ui.label(
                RichText::new("Plugins are discovered on first use.")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(active_palette(ui.ctx()).text_muted),
            );
        }
        Some(catalog) => {
            if catalog.plugins.is_empty() {
                ui.label(
                    RichText::new("No region plugin installed. Set PHOTON_PLUGIN_DIRS or install one under ~/.local/share/photon/plugins.")
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(active_palette(ui.ctx()).text_muted),
                );
            }
            for plugin in catalog.plugins.iter().take(3) {
                let entry = PluginCatalogEntry {
                    id: plugin.id.clone(),
                    name: plugin.name.clone(),
                    version: plugin.version.clone(),
                    detail: operations_label(&plugin.operations),
                    availability: if plugin.available {
                        PluginAvailabilityBadge::Available
                    } else {
                        PluginAvailabilityBadge::Incompatible
                    },
                };
                plugin_catalog_row(
                    ui,
                    &entry,
                    plugin.available,
                    if plugin.available { "Run" } else { "—" },
                );
            }
            for rejected in &catalog.rejected {
                ui.label(
                    RichText::new(format!(
                        "Rejected {}: {}",
                        rejected.manifest_path, rejected.message
                    ))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(active_palette(ui.ctx()).danger),
                );
            }
        }
    }
}

fn render_tools_card(ui: &mut Ui, ctx: &RegionPanelCtx<'_>, intents: &mut Vec<ViewerUiIntent>) {
    card(ui, "ocr-card-tools", |ui| {
        section_heading(ui, "OCR & Translate");
        ui.add_space(4.0);
        let active_kind = active_tool_kind(ctx.state);
        for kind in TOOL_KINDS {
            let supported = ctx
                .catalog
                .map(|c| c.available_for(kind.operation()).is_some())
                .unwrap_or(false);
            let selected = active_kind == Some(kind);
            let btn = egui::Button::new(RichText::new(kind.label()).strong()).selected(selected);
            let resp = ui
                .push_id(format!("btn-ocr-tool-{}", kind_slug(kind)), |ui| {
                    ui.add_enabled(supported, btn)
                })
                .inner;
            if resp.clicked() {
                push_tool_toggle(kind, selected, intents);
            }
            if !supported {
                resp.on_hover_text("No installed plugin supports this operation");
            }
        }
        render_catalog(ui, ctx.catalog);
    });
}

fn render_options_card(
    ui: &mut Ui,
    ctx: &mut RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
) {
    card(ui, "ocr-card-options", |ui| {
        section_heading(ui, "Tool Options");
        ui.add_space(4.0);
        let original = ctx.draft.clone().unwrap_or_else(|| RegionDraft {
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

        ui.horizontal(|ui| {
            ui.label("Source");
            dirty |= ui.text_edit_singleline(&mut next.source_language).changed();
            ui.label("Target");
            dirty |= ui.text_edit_singleline(&mut next.target_language).changed();
        });
        egui::ComboBox::from_id_salt("ocr-translate-live")
            .selected_text(match next.translate_live {
                TranslateLivePolicy::Auto => "Live: auto",
                TranslateLivePolicy::Always => "Live: always",
                TranslateLivePolicy::Never => "Live: on release",
            })
            .show_ui(ui, |ui| {
                for policy in [
                    TranslateLivePolicy::Auto,
                    TranslateLivePolicy::Always,
                    TranslateLivePolicy::Never,
                ] {
                    if ui
                        .selectable_label(next.translate_live == policy, policy.as_str())
                        .clicked()
                    {
                        next.translate_live = policy;
                        dirty = true;
                    }
                }
            });
        // Small toggles apply immediately (overlay only, no job submit).
        let mut show_ocr = ctx.state.region_show_ocr;
        let mut show_translation = ctx.state.region_show_translation;
        let mut fit = next.fit_text_to_box;
        ui.horizontal(|ui| {
            let ocr_resp = ui
                .push_id("ocr-toggle-show-ocr", |ui| {
                    ui.checkbox(&mut show_ocr, "Show OCR")
                })
                .inner;
            if ocr_resp.changed() {
                intents.push(ViewerUiIntent::ToggleRegionOverlay {
                    ocr: Some(show_ocr),
                    translation: None,
                });
            }
            ui.scope(|ui| {
                ui.push_id("ocr-toggle-show-translation", |ui| {
                    if ui
                        .checkbox(&mut show_translation, "Show translation")
                        .changed()
                    {
                        intents.push(ViewerUiIntent::ToggleRegionOverlay {
                            ocr: None,
                            translation: Some(show_translation),
                        });
                    }
                });
            });
        });
        ui.scope(|ui| {
            ui.push_id("ocr-toggle-fit-text", |ui| {
                if ui.checkbox(&mut fit, "Fit text to box").changed() {
                    next.fit_text_to_box = fit;
                    dirty = true;
                }
            });
        });

        if dirty {
            *ctx.draft = Some(next.clone());
        }

        ui.horizontal(|ui| {
            let can_apply = ctx.draft.is_some() && next != original;
            if ui
                .add_enabled(can_apply, egui::Button::new("Apply"))
                .clicked()
            {
                let cfg = RegionOcrConfig {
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
            if ui
                .add_enabled(ctx.draft.is_some(), egui::Button::new("Reset"))
                .clicked()
            {
                *ctx.draft = None;
            }
        });

        // Manifest-driven parameter rows for the preferred plugin.
        if let Some(catalog) = ctx.catalog {
            let plugin = catalog.plugins.iter().find(|p| p.available);
            if let Some(plugin) = plugin
                && !plugin.params.is_empty()
            {
                ui.separator();
                for param in &plugin.params {
                    render_param(ui, param, ctx.params);
                }
            }
        }
    });
}

fn render_param(
    ui: &mut Ui,
    param: &ViewerPluginParam,
    params: &mut std::collections::BTreeMap<String, serde_json::Value>,
) {
    let current = params
        .get(&param.key)
        .cloned()
        .or_else(|| param.default.clone())
        .unwrap_or(serde_json::Value::Null);
    ui.horizontal(|ui| {
        ui.label(&param.label);
        match param.kind.as_str() {
            "bool" => {
                let mut v = current.as_bool().unwrap_or(false);
                if ui.checkbox(&mut v, "").changed() {
                    params.insert(param.key.clone(), serde_json::json!(v));
                }
            }
            "enum" | "language" => {
                let text = current.as_str().unwrap_or_default().to_owned();
                let mut selected = text.clone();
                egui::ComboBox::from_id_salt(format!("ocr-param-{}", param.key))
                    .selected_text(&text)
                    .show_ui(ui, |ui| {
                        for option in &param.options {
                            if ui.selectable_label(&text == option, option).clicked() {
                                selected = option.clone();
                            }
                        }
                    });
                if selected != text {
                    params.insert(param.key.clone(), serde_json::json!(selected));
                }
            }
            "int" => {
                let mut v = current.as_i64().unwrap_or(0);
                if ui.add(egui::DragValue::new(&mut v)).changed() {
                    params.insert(param.key.clone(), serde_json::json!(v));
                }
            }
            "float" => {
                let mut v = current.as_f64().unwrap_or(0.0);
                if ui.add(egui::DragValue::new(&mut v)).changed() {
                    params.insert(param.key.clone(), serde_json::json!(v));
                }
            }
            _ => {
                let mut text = current.as_str().unwrap_or_default().to_owned();
                if ui.text_edit_singleline(&mut text).changed() {
                    params.insert(param.key.clone(), serde_json::json!(text));
                }
            }
        }
    });
}

fn render_results_card(ui: &mut Ui, ctx: &RegionPanelCtx<'_>, intents: &mut Vec<ViewerUiIntent>) {
    card(ui, "ocr-card-results", |ui| {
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
                ui.label(
                    RichText::new(format!("{code}: {message}"))
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(active_palette(ui.ctx()).danger),
                );
            }
            _ => {}
        }

        let Some(result) = &ctx.state.region_result else {
            if !matches!(ctx.state.region_job, Some(RegionJobStatus::Running { .. })) {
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

        ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
            for (idx, block) in result.ocr_blocks.iter().enumerate() {
                ui.label(
                    RichText::new(format!("{}. {}", idx + 1, block.text))
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(active_palette(ui.ctx()).text_secondary),
                );
            }
        });
    });
}

fn operations_label(operations: &[ViewerRegionOperation]) -> String {
    if operations.is_empty() {
        return "all operations".to_owned();
    }
    operations
        .iter()
        .map(|op| op.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn kind_slug(kind: RegionToolKind) -> &'static str {
    match kind {
        RegionToolKind::Ocr => "ocr",
        RegionToolKind::Translate => "translate",
        RegionToolKind::Both => "both",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2, Rect, Vec2};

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
                );
            });
        });
        output.textures_delta.clear();
        intents
    }

    #[test]
    fn panel_renders_all_three_cards_without_intents() {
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
                render_region_panel_tracked(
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
        // Frame 1 lays the cards out so the node rect exists.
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
                    render_region_panel_tracked(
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
        for expected in [
            "btn-ocr-tool-ocr",
            "btn-ocr-tool-translate",
            "btn-ocr-tool-both",
        ] {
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
        // No catalog yet: every tool is disabled but still hit-testable.
        assert!(!ocr_node.enabled);
        assert!(intents.is_empty(), "rendering must not emit commands");
    }

    #[test]
    fn clicking_a_tool_node_arms_that_tool_through_one_command_path() {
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
        let intents = click_node(&ctx, &state, Some(&catalog), "btn-ocr-tool-translate");
        assert_eq!(intents.len(), 2, "got {intents:?}");
        assert_eq!(
            intents[0],
            ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: Some(RegionToolKind::Translate)
            })
        );
        assert_eq!(intents[1], ViewerUiIntent::RegionToolToggled(false));
        // Clicking the armed tool again disarms + clears the previous result.
        let armed = ViewerState {
            region_tool: RegionToolState::Armed {
                tool: RegionToolKind::Translate,
            },
            ..ViewerState::default()
        };
        let intents = click_node(&ctx, &armed, Some(&catalog), "btn-ocr-tool-translate");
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
    }

    #[test]
    fn catalog_operations_label_lists_operations() {
        assert_eq!(
            operations_label(&[ViewerRegionOperation::Ocr, ViewerRegionOperation::Translate]),
            "ocr, translate"
        );
        assert_eq!(operations_label(&[]), "all operations");
    }
}
