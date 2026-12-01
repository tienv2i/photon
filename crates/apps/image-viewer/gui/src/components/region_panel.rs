//! Right-side **OCR & Translate** sidebar body built with L2 `comp-egui-kit` primitives
//! inside `sidebar_panel` / `floating_panel` (no nested card chrome).
//!
//! Layout structure (4 cohesive sections):
//! 1. Compact `28 pt` Tool Strip: `[Region | Pointer]` segmented control + `[Options Popover]` + `[Settings]`
//! 2. 4-Row Config Grid (`setting_row`, right-aligned `ComboBox`, immediate commit):
//!    `OCR Model`, `Source Lang`, `Target Lang` (`-- None --` = OCR only) + swap `⇄`, `Engine`
//! 3. Results & Progress: split `Original` + `Translated` scrollable boxes + `plugin_job_progress_row`
//! 4. `Translation Regions`: multi-region list synchronized with canvas overlays (select, show/hide, retry, delete)

use comp_egui_kit::{
    DesignTokens, Icon, InlineNoticeTone, PluginJobProgress, PluginParamField, PluginParamKind,
    PopupMenuEntry, PopupMenuItem, PopupMenuOptions, SegmentOption, active_palette,
    inline_notice_banner, param_control, plugin_job_progress_row, popup_menu_with_options,
    section_heading, segmented_control_sized, setting_row, toolbar_icon_button, truncated_label,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{ComboBox, CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui, Vec2};
use viewer_protocol::{
    RegionJobStatus, RegionOcrConfig, RegionOverlayEntry, RegionToolKind, TranslateLivePolicy,
    ViewerCommand, ViewerPluginCatalog, ViewerPluginParam, ViewerRegionOperation,
    ViewerRegionResult, ViewerState,
};

use super::ViewerUiIntent;

const SOURCE_LANG_PRESETS: &[(&str, &str)] = &[
    ("auto", "Auto Detect"),
    ("en", "English (en)"),
    ("vi", "Vietnamese (vi)"),
    ("ja", "Japanese (ja)"),
    ("ko", "Korean (ko)"),
    ("zh", "Chinese (zh)"),
    ("zh-Hant", "Chinese Trad (zh-Hant)"),
    ("fr", "French (fr)"),
    ("de", "German (de)"),
    ("es", "Spanish (es)"),
];

const TARGET_LANG_PRESETS: &[(&str, &str)] = &[
    ("", "-- None -- (OCR only)"),
    ("vi", "Vietnamese (vi)"),
    ("en", "English (en)"),
    ("ja", "Japanese (ja)"),
    ("ko", "Korean (ko)"),
    ("zh", "Chinese (zh)"),
    ("zh-Hant", "Chinese Trad (zh-Hant)"),
    ("fr", "French (fr)"),
    ("de", "German (de)"),
    ("es", "Spanish (es)"),
];

pub struct RegionPanelCtx<'a> {
    pub state: &'a ViewerState,
    pub catalog: Option<&'a ViewerPluginCatalog>,
    /// Plugin manifest parameter overrides keyed by param key.
    pub params: &'a mut std::collections::BTreeMap<String, serde_json::Value>,
    /// Effective durable OCR/Translate configuration.
    pub config: &'a RegionOcrConfig,
    /// `false` = default `Region` marquee draw mode; `true` = `Pointer` (pan & click-select overlays).
    pub ocr_pointer_mode: bool,
    /// State flag for the secondary Options popover (`popup_menu_with_options`).
    pub options_menu_open: &'a mut bool,
}

/// Render the OCR & Translate sidebar body and record semantic nodes for `debug action`.
pub fn render_region_panel(
    ui: &mut Ui,
    mut ctx: RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    render_tool_strip(ui, &mut ctx, intents, semantics);
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);

    render_config_rows(ui, &mut ctx, intents, semantics);
    render_extra_plugin_params(ui, &mut ctx);
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);

    render_results_and_progress(ui, &ctx, intents, semantics);
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(6.0);

    render_regions_list(ui, &ctx, intents, semantics);
}

fn render_tool_strip(
    ui: &mut Ui,
    ctx: &mut RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let any_ocr_plugin = ctx.catalog.is_some_and(|c| {
        c.plugins
            .iter()
            .any(|p| p.supports(ViewerRegionOperation::Ocr))
    });
    let region_selected = !ctx.ocr_pointer_mode;
    let pointer_selected = ctx.ocr_pointer_mode;
    let tool_kind = if ctx.config.translate_enabled {
        RegionToolKind::Both
    } else {
        RegionToolKind::Ocr
    };

    let row_w = ui.available_width().max(180.0);
    let btn_sz = DesignTokens::CONTROL_HEIGHT; // 28 pt
    let right_controls_w = btn_sz * 2.0 + DesignTokens::SPACE_XS;
    let seg_w = (row_w - right_controls_w - DesignTokens::SPACE_SM).clamp(112.0, 210.0);

    let mut options_btn_rect = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
        let seg_opts = [
            SegmentOption {
                id: "btn-ocr-tool-ocr",
                label: "Region",
                icon: Some(Icon::SelectRect),
                tooltip: "Draw OCR frame on canvas (hold Space or Middle-drag to pan)",
            },
            SegmentOption {
                id: "btn-ocr-tool-pointer",
                label: "Pointer",
                icon: Some(Icon::Hand),
                tooltip: "Pan image and click existing OCR overlay boxes",
            },
        ];
        let seg_out = segmented_control_sized(
            ui,
            &seg_opts,
            if pointer_selected { 1 } else { 0 },
            seg_w,
            btn_sz,
        );
        if let Some(&rect) = seg_out.item_rects.first() {
            semantics.push(ViewportSemanticNode {
                id: "btn-ocr-tool-ocr".to_owned(),
                role: "button".to_owned(),
                label: "OCR Region Tool".to_owned(),
                rect: Some(rect),
                enabled: any_ocr_plugin,
                selected: region_selected,
                visible: true,
                value: Some(if region_selected { "region" } else { "idle" }.to_owned()),
            });
        }
        if let Some(&rect) = seg_out.item_rects.get(1) {
            semantics.push(ViewportSemanticNode {
                id: "btn-ocr-tool-pointer".to_owned(),
                role: "button".to_owned(),
                label: "Pointer Pan & Select".to_owned(),
                rect: Some(rect),
                enabled: true,
                selected: pointer_selected,
                visible: true,
                value: Some(if pointer_selected { "pointer" } else { "idle" }.to_owned()),
            });
        }
        if let Some(clicked_idx) = seg_out.clicked_index {
            match clicked_idx {
                0 => {
                    if !any_ocr_plugin {
                        intents.push(ViewerUiIntent::RegionNoPluginInstalled);
                    } else if region_selected && ctx.state.region_tool.is_capturing() {
                        intents.push(ViewerUiIntent::SetOcrPointerMode(true));
                        intents.push(ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                            tool: None,
                        }));
                        intents.push(ViewerUiIntent::RegionToolToggled(true));
                    } else {
                        intents.push(ViewerUiIntent::SetOcrPointerMode(false));
                        intents.push(ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                            tool: Some(tool_kind),
                        }));
                        intents.push(ViewerUiIntent::RegionToolToggled(false));
                    }
                }
                1 => {
                    intents.push(ViewerUiIntent::SetOcrPointerMode(true));
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                        tool: None,
                    }));
                    intents.push(ViewerUiIntent::RegionToolToggled(true));
                }
                _ => {}
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = DesignTokens::SPACE_XS;
            let settings_resp = toolbar_icon_button(
                ui,
                Icon::Settings,
                false,
                true,
                "Open Plugin Settings (Tab Plugins / Engine Settings)",
                btn_sz,
            );
            semantics.record_response(
                "btn-ocr-plugin-settings",
                "button",
                "Plugin Settings",
                &settings_resp,
                false,
                (!ctx.config.preferred_plugin.is_empty())
                    .then(|| ctx.config.preferred_plugin.clone()),
            );
            if settings_resp.clicked() {
                let target_plugin = (!ctx.config.preferred_plugin.is_empty())
                    .then(|| ctx.config.preferred_plugin.clone())
                    .or_else(|| resolve_primary_plugin_id(ctx.catalog, ""));
                intents.push(ViewerUiIntent::OpenOcrPluginSettings(target_plugin));
            }

            let opt_resp = toolbar_icon_button(
                ui,
                Icon::Sliders,
                *ctx.options_menu_open,
                true,
                "OCR & Overlay Options",
                btn_sz,
            );
            semantics.record_response(
                "btn-ocr-options",
                "button",
                "OCR Options",
                &opt_resp,
                *ctx.options_menu_open,
                None,
            );
            if opt_resp.clicked() {
                *ctx.options_menu_open = !*ctx.options_menu_open;
            }
            options_btn_rect = Some(opt_resp.rect);
        });
    });

    if *ctx.options_menu_open
        && let Some(tr) = options_btn_rect
    {
        let overlay_on = ctx.state.region_show_ocr || ctx.state.region_show_translation;
        let has_any_overlay = !ctx.state.region_entries.is_empty()
            || ctx.state.region_result.is_some()
            || ctx.state.region_job.is_some();
        let live = ctx.config.translate_live;
        let entries = [
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ocr-opt-overlay",
                label: "Show Overlay",
                shortcut: "",
                icon: Some(if overlay_on { Icon::Eye } else { Icon::EyeOff }),
                enabled: true,
                danger: false,
                active: overlay_on,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ocr-opt-fit",
                label: "Fit Text to Box",
                shortcut: "",
                icon: Some(Icon::FitView),
                enabled: true,
                danger: false,
                active: ctx.config.fit_text_to_box,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ocr-opt-live-auto",
                label: "Live Translate: Auto",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: live == TranslateLivePolicy::Auto,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ocr-opt-live-always",
                label: "Live Translate: Always",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: live == TranslateLivePolicy::Always,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ocr-opt-live-never",
                label: "Live Translate: Never",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: live == TranslateLivePolicy::Never,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ocr-opt-clear-all",
                label: "Clear All Overlays",
                shortcut: "",
                icon: Some(Icon::Trash),
                enabled: has_any_overlay,
                danger: true,
                active: false,
            }),
        ];
        let anchor = egui::Pos2::new(tr.left(), tr.bottom() + 4.0);
        let menu_out = popup_menu_with_options(
            ui.ctx(),
            "ocr_panel_options_popover",
            anchor,
            &entries,
            ctx.options_menu_open,
            PopupMenuOptions {
                trigger_rect: Some(tr),
                trailing_check: true,
                stay_open_ids: &[
                    "ocr-opt-overlay",
                    "ocr-opt-fit",
                    "ocr-opt-live-auto",
                    "ocr-opt-live-always",
                    "ocr-opt-live-never",
                ],
            },
        );
        if let Some(clicked_id) = menu_out.clicked_id {
            match clicked_id.as_str() {
                "ocr-opt-overlay" => {
                    let next_on = !overlay_on;
                    intents.push(ViewerUiIntent::ToggleRegionOverlay {
                        ocr: Some(next_on),
                        translation: Some(next_on),
                    });
                }
                "ocr-opt-fit" => {
                    let mut cfg = ctx.config.clone();
                    cfg.fit_text_to_box = !cfg.fit_text_to_box;
                    intents.push(ViewerUiIntent::ApplyRegionOptions(cfg.sanitized()));
                }
                "ocr-opt-live-auto" => {
                    let mut cfg = ctx.config.clone();
                    cfg.translate_live = TranslateLivePolicy::Auto;
                    intents.push(ViewerUiIntent::ApplyRegionOptions(cfg.sanitized()));
                }
                "ocr-opt-live-always" => {
                    let mut cfg = ctx.config.clone();
                    cfg.translate_live = TranslateLivePolicy::Always;
                    intents.push(ViewerUiIntent::ApplyRegionOptions(cfg.sanitized()));
                }
                "ocr-opt-live-never" => {
                    let mut cfg = ctx.config.clone();
                    cfg.translate_live = TranslateLivePolicy::Never;
                    intents.push(ViewerUiIntent::ApplyRegionOptions(cfg.sanitized()));
                }
                "ocr-opt-clear-all" => {
                    intents.push(ViewerUiIntent::Domain(ViewerCommand::ClearRegionResult));
                }
                _ => {}
            }
        }
    }

    match ctx.catalog {
        None => {
            ui.add_space(4.0);
            inline_notice_banner(
                ui,
                "Discovering installed OCR plugins...",
                InlineNoticeTone::Info,
            );
        }
        Some(catalog) if catalog.plugins.is_empty() => {
            ui.add_space(4.0);
            inline_notice_banner(
                ui,
                "No OCR/Translate plugin installed. Open Settings → Plugins to install or enable one.",
                InlineNoticeTone::Warning,
            );
        }
        Some(catalog) if !catalog.rejected.is_empty() => {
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
        Some(_) => {}
    }
}

fn render_config_rows(
    ui: &mut Ui,
    ctx: &mut RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let mut updated_cfg: Option<RegionOcrConfig> = None;

    // 1. OCR Model
    let model_options = collect_ocr_model_options(ctx.catalog, &ctx.config.preferred_plugin);
    let selected_model_lbl = if ctx.config.ocr_model.is_empty() {
        "Auto"
    } else {
        ctx.config.ocr_model.as_str()
    };
    let mut model_rect = None;
    setting_row(ui, "OCR Model", |ui, ctrl_w| {
        let cb = ComboBox::from_id_salt("ocr_panel_model_combo")
            .selected_text(selected_model_lbl)
            .width(ctrl_w)
            .show_ui(ui, |ui| {
                let mut cur = ctx.config.ocr_model.clone();
                if ui
                    .selectable_value(&mut cur, String::new(), "Auto")
                    .clicked()
                {
                    let mut cfg = ctx.config.clone();
                    cfg.ocr_model.clear();
                    updated_cfg = Some(cfg);
                }
                for opt in &model_options {
                    if ui.selectable_value(&mut cur, opt.clone(), opt).clicked() {
                        let mut cfg = ctx.config.clone();
                        cfg.ocr_model = opt.clone();
                        updated_cfg = Some(cfg);
                    }
                }
            });
        model_rect = Some(cb.response.rect);
    });
    semantics.push(ViewportSemanticNode {
        id: "select-ocr-model".to_owned(),
        role: "combobox".to_owned(),
        label: "OCR Model".to_owned(),
        rect: model_rect,
        enabled: true,
        selected: false,
        visible: true,
        value: Some(selected_model_lbl.to_owned()),
    });

    // 2. Source Lang
    let mut source_options: Vec<(String, String)> = SOURCE_LANG_PRESETS
        .iter()
        .map(|(code, label)| ((*code).to_owned(), (*label).to_owned()))
        .collect();
    append_extra_lang_options(&mut source_options, ctx.catalog, "source_language");
    if !source_options
        .iter()
        .any(|(code, _)| code == &ctx.config.source_language)
    {
        source_options.push((
            ctx.config.source_language.clone(),
            ctx.config.source_language.clone(),
        ));
    }
    let cur_source_lbl = source_options
        .iter()
        .find(|(code, _)| code == &ctx.config.source_language)
        .map(|(_, lbl)| lbl.clone())
        .unwrap_or_else(|| ctx.config.source_language.clone());
    let mut src_rect = None;
    setting_row(ui, "Source Lang", |ui, ctrl_w| {
        let cb = ComboBox::from_id_salt("ocr_panel_source_lang")
            .selected_text(&cur_source_lbl)
            .width(ctrl_w)
            .show_ui(ui, |ui| {
                for (code, lbl) in &source_options {
                    let selected = &ctx.config.source_language == code;
                    if ui.selectable_label(selected, lbl).clicked() && !selected {
                        let mut cfg = ctx.config.clone();
                        cfg.source_language = code.clone();
                        updated_cfg = Some(cfg);
                    }
                }
            });
        src_rect = Some(cb.response.rect);
    });
    semantics.push(ViewportSemanticNode {
        id: "select-ocr-source-lang".to_owned(),
        role: "combobox".to_owned(),
        label: "Source Language".to_owned(),
        rect: src_rect,
        enabled: true,
        selected: false,
        visible: true,
        value: Some(ctx.config.source_language.clone()),
    });

    // 3. Target Lang (`-- None --` = OCR only; language chosen = OCR + Translate) + compact Swap button
    let mut target_options: Vec<(String, String)> = TARGET_LANG_PRESETS
        .iter()
        .map(|(code, label)| ((*code).to_owned(), (*label).to_owned()))
        .collect();
    append_extra_lang_options(&mut target_options, ctx.catalog, "target_language");
    if ctx.config.translate_enabled
        && !target_options
            .iter()
            .any(|(code, _)| code == &ctx.config.target_language)
    {
        target_options.push((
            ctx.config.target_language.clone(),
            ctx.config.target_language.clone(),
        ));
    }
    let active_target_code = if ctx.config.translate_enabled {
        ctx.config.target_language.as_str()
    } else {
        ""
    };
    let cur_target_lbl = target_options
        .iter()
        .find(|(code, _)| code == active_target_code)
        .map(|(_, lbl)| lbl.clone())
        .unwrap_or_else(|| ctx.config.target_language.clone());
    let can_swap = ctx.config.translate_enabled
        && !ctx.config.source_language.eq_ignore_ascii_case("auto")
        && ctx.config.source_language != ctx.config.target_language;

    let mut tgt_rect = None;
    setting_row(ui, "Target Lang", |ui, ctrl_w| {
        let gap = DesignTokens::SPACE_XS;
        let swap_side = DesignTokens::CONTROL_HEIGHT;
        let combo_w = (ctrl_w - swap_side - gap).max(72.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let combo_resp = ComboBox::from_id_salt("ocr_panel_target_lang")
                .selected_text(&cur_target_lbl)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    for (code, lbl) in &target_options {
                        let selected = active_target_code == code;
                        if ui.selectable_label(selected, lbl).clicked() && !selected {
                            let mut cfg = ctx.config.clone();
                            if code.is_empty() {
                                cfg.translate_enabled = false;
                            } else {
                                cfg.translate_enabled = true;
                                cfg.target_language = code.clone();
                            }
                            updated_cfg = Some(cfg);
                        }
                    }
                })
                .response;
            tgt_rect = Some(combo_resp.rect);
            let swap_resp = toolbar_icon_button(
                ui,
                Icon::SwapColors,
                false,
                can_swap,
                "Swap Source and Target languages",
                swap_side,
            );
            semantics.record_response(
                "btn-ocr-swap-langs",
                "button",
                "Swap Languages",
                &swap_resp,
                false,
                None,
            );
            if swap_resp.clicked() && can_swap {
                let mut cfg = ctx.config.clone();
                std::mem::swap(&mut cfg.source_language, &mut cfg.target_language);
                updated_cfg = Some(cfg);
            }
        });
    });
    semantics.push(ViewportSemanticNode {
        id: "select-ocr-target-lang".to_owned(),
        role: "combobox".to_owned(),
        label: "Target Language".to_owned(),
        rect: tgt_rect,
        enabled: true,
        selected: false,
        visible: true,
        value: Some(if ctx.config.translate_enabled {
            ctx.config.target_language.clone()
        } else {
            "none".to_owned()
        }),
    });

    // 4. Engine (automatically disabled when Target Lang == -- None --)
    let engine_options: Vec<(String, String)> = ctx
        .catalog
        .map(|cat| {
            cat.plugins
                .iter()
                .filter(|p| p.supports(ViewerRegionOperation::Translate))
                .map(|p| (p.id.clone(), format!("{} ({})", p.name, p.version)))
                .collect()
        })
        .unwrap_or_default();
    let cur_engine_lbl = if ctx.config.preferred_plugin.is_empty() {
        "Auto".to_owned()
    } else {
        engine_options
            .iter()
            .find(|(id, _)| id == &ctx.config.preferred_plugin)
            .map(|(_, lbl)| lbl.clone())
            .unwrap_or_else(|| ctx.config.preferred_plugin.clone())
    };
    let engine_enabled = ctx.config.translate_enabled;
    let mut engine_rect = None;
    ui.add_enabled_ui(engine_enabled, |ui| {
        setting_row(ui, "Engine", |ui, ctrl_w| {
            let cb = ComboBox::from_id_salt("ocr_panel_engine_combo")
                .selected_text(&cur_engine_lbl)
                .width(ctrl_w)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(ctx.config.preferred_plugin.is_empty(), "Auto")
                        .clicked()
                        && !ctx.config.preferred_plugin.is_empty()
                    {
                        let mut cfg = ctx.config.clone();
                        cfg.preferred_plugin.clear();
                        updated_cfg = Some(cfg);
                    }
                    for (pid, lbl) in &engine_options {
                        let selected = &ctx.config.preferred_plugin == pid;
                        if ui.selectable_label(selected, lbl).clicked() && !selected {
                            let mut cfg = ctx.config.clone();
                            cfg.preferred_plugin = pid.clone();
                            updated_cfg = Some(cfg);
                        }
                    }
                });
            engine_rect = Some(cb.response.rect);
        });
    });
    semantics.push(ViewportSemanticNode {
        id: "select-ocr-engine".to_owned(),
        role: "combobox".to_owned(),
        label: "Translation Engine".to_owned(),
        rect: engine_rect,
        enabled: engine_enabled,
        selected: false,
        visible: true,
        value: Some(if engine_enabled {
            cur_engine_lbl
        } else {
            "disabled".to_owned()
        }),
    });

    if let Some(cfg) = updated_cfg {
        let prev_translate = ctx.config.translate_enabled;
        let clean = cfg.sanitized();
        let next_translate = clean.translate_enabled;
        intents.push(ViewerUiIntent::ApplyRegionOptions(clean));
        if prev_translate != next_translate && !ctx.ocr_pointer_mode {
            let next_tool = if next_translate {
                RegionToolKind::Both
            } else {
                RegionToolKind::Ocr
            };
            intents.push(ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: Some(next_tool),
            }));
        }
    }
}

fn render_extra_plugin_params(ui: &mut Ui, ctx: &mut RegionPanelCtx<'_>) {
    let Some(catalog) = ctx.catalog else {
        return;
    };
    let plugin = catalog
        .plugins
        .iter()
        .find(|p| p.available && p.id == ctx.config.preferred_plugin)
        .or_else(|| catalog.plugins.iter().find(|p| p.available));
    let Some(plugin) = plugin else {
        return;
    };
    let extra_params: Vec<&ViewerPluginParam> = plugin
        .params
        .iter()
        .filter(|p| {
            !matches!(
                p.key.as_str(),
                "model" | "ocr_model" | "source_language" | "target_language"
            )
        })
        .collect();
    if extra_params.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    section_heading(ui, "Plugin Parameters");
    ui.add_space(2.0);
    for param in extra_params {
        render_param(ui, &plugin.id, param, ctx.params);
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

fn selected_region_result(state: &ViewerState) -> Option<&ViewerRegionResult> {
    if let Some(sel_id) = state.selected_region_id.as_deref()
        && let Some(entry) = state.region_entries.iter().find(|e| e.region_id == sel_id)
    {
        if !entry.result.ocr_blocks.is_empty() || !entry.result.translations.is_empty() {
            return Some(&entry.result);
        }
        return None;
    }
    state
        .region_entries
        .last()
        .filter(|e| !e.result.ocr_blocks.is_empty() || !e.result.translations.is_empty())
        .map(|e| &e.result)
        .or(state.region_result.as_ref())
}

fn render_results_and_progress(
    ui: &mut Ui,
    ctx: &RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let active_res = selected_region_result(ctx.state);
    let original_text = active_res
        .map(|r| {
            r.ocr_blocks
                .iter()
                .map(|b| b.text.as_str())
                .filter(|t| !t.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let translated_text = active_res
        .map(|r| {
            r.translations
                .iter()
                .map(|t| t.translated_text.as_str())
                .filter(|t| !t.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();

    let orig_meta = active_res.and_then(|r| {
        if r.ocr_blocks.is_empty() {
            return None;
        }
        let avg_conf = r.ocr_blocks.iter().map(|b| b.confidence).sum::<f32>()
            / (r.ocr_blocks.len() as f32).max(1.0);
        let lang = r
            .ocr_blocks
            .iter()
            .find_map(|b| b.language.as_deref())
            .or(r.source_language.as_deref());
        Some(match lang {
            Some(l) if !l.is_empty() => format!("{l} · {:.0}%", avg_conf * 100.0),
            _ => format!("{:.0}%", avg_conf * 100.0),
        })
    });

    // Box 1: Original
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Original")
                .size(DesignTokens::TEXT_CONTROL)
                .strong()
                .color(pal.text_primary),
        );
        if let Some(meta) = &orig_meta {
            ui.label(
                RichText::new(meta)
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let copy_r = toolbar_icon_button(
                ui,
                Icon::Copy,
                false,
                !original_text.is_empty(),
                "Copy Original OCR Text",
                22.0,
            );
            semantics.record_response(
                "btn-ocr-copy-original",
                "button",
                "Copy Original",
                &copy_r,
                false,
                None,
            );
            if copy_r.clicked() && !original_text.is_empty() {
                intents.push(ViewerUiIntent::CopyText(original_text.clone()));
            }
        });
    });
    render_text_well(
        ui,
        "ocr_original_text_box",
        &original_text,
        "Draw a region on the image to run OCR.",
    );

    ui.add_space(6.0);

    // Box 2: Translated
    let trans_meta = active_res.and_then(|r| {
        r.translations.first().map(|t| {
            let src = if t.source_language.is_empty() {
                "auto"
            } else {
                &t.source_language
            };
            let dst = if t.target_language.is_empty() {
                ctx.config.target_language.as_str()
            } else {
                &t.target_language
            };
            format!("{src} → {dst}")
        })
    });
    let can_retry = ctx.state.selected_region_id.is_some() || !ctx.state.region_entries.is_empty();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Translated")
                .size(DesignTokens::TEXT_CONTROL)
                .strong()
                .color(pal.text_primary),
        );
        if let Some(meta) = &trans_meta {
            ui.label(
                RichText::new(meta)
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let copy_r = toolbar_icon_button(
                ui,
                Icon::Copy,
                false,
                !translated_text.is_empty(),
                "Copy Translated Text",
                22.0,
            );
            semantics.record_response(
                "btn-ocr-copy-translated",
                "button",
                "Copy Translation",
                &copy_r,
                false,
                None,
            );
            if copy_r.clicked() && !translated_text.is_empty() {
                intents.push(ViewerUiIntent::CopyText(translated_text.clone()));
            }

            let retry_r = toolbar_icon_button(
                ui,
                Icon::Refresh,
                false,
                can_retry,
                "Retry Selected Region",
                22.0,
            );
            semantics.record_response(
                "btn-ocr-retry-selected",
                "button",
                "Retry Region",
                &retry_r,
                false,
                None,
            );
            if retry_r.clicked() && can_retry {
                intents.push(ViewerUiIntent::RetryRegionEntry(
                    ctx.state.selected_region_id.clone(),
                ));
            }
        });
    });
    let trans_placeholder = if !ctx.config.translate_enabled {
        "Translation off (-- None --)"
    } else if !original_text.is_empty() {
        "No translation yet — click Retry to translate."
    } else {
        "Translated text will appear here."
    };
    let displayed_trans = if ctx.config.translate_enabled {
        translated_text.as_str()
    } else {
        ""
    };
    render_text_well(
        ui,
        "ocr_translated_text_box",
        displayed_trans,
        trans_placeholder,
    );

    // 3. Processing progress row directly below the two boxes
    match &ctx.state.region_job {
        Some(RegionJobStatus::Running {
            stage,
            message,
            percent,
        }) => {
            ui.add_space(6.0);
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
            ui.add_space(6.0);
            let progress = PluginJobProgress {
                stage: "Queued".to_owned(),
                message: "Waiting for plugin…".to_owned(),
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
            ui.add_space(6.0);
            inline_notice_banner(ui, &format!("{code}: {message}"), InlineNoticeTone::Danger);
        }
        Some(RegionJobStatus::Cancelled) => {
            ui.add_space(4.0);
            ui.label(
                RichText::new("Status: Last region job cancelled.")
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        }
        _ => {}
    }
}

fn render_text_well(ui: &mut Ui, id_salt: &str, text: &str, placeholder: &str) {
    let pal = active_palette(ui.ctx());
    let well_w = ui.available_width().max(120.0);
    Frame::NONE
        .fill(pal.bg_canvas)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
        .inner_margin(Margin::same(DesignTokens::SPACE_SM as i8))
        .show(ui, |ui| {
            ui.set_width((well_w - DesignTokens::SPACE_SM * 2.0).max(80.0));
            ui.set_min_height(46.0);
            ScrollArea::vertical()
                .id_salt(id_salt)
                .max_height(84.0)
                .show(ui, |ui| {
                    if text.trim().is_empty() {
                        ui.label(
                            RichText::new(placeholder)
                                .size(DesignTokens::TEXT_CAPTION)
                                .color(pal.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(text)
                                .size(DesignTokens::TEXT_CONTROL)
                                .color(pal.text_primary),
                        );
                    }
                });
        });
}

fn region_entry_preview(entry: &RegionOverlayEntry) -> String {
    let first_trans = entry
        .result
        .translations
        .first()
        .map(|t| t.translated_text.trim())
        .filter(|s| !s.is_empty());
    let first_ocr = entry
        .result
        .ocr_blocks
        .first()
        .map(|b| b.text.trim())
        .filter(|s| !s.is_empty());
    match first_trans.or(first_ocr) {
        Some(line) => {
            let single = line.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("\"{single}\"")
        }
        None => match &entry.status {
            RegionJobStatus::Queued => "queued…".to_owned(),
            RegionJobStatus::Running { stage, .. } => format!("{stage}…"),
            RegionJobStatus::Failed { code, .. } => format!("failed ({code})"),
            RegionJobStatus::Cancelled => "cancelled".to_owned(),
            RegionJobStatus::Done => "empty".to_owned(),
        },
    }
}

fn render_regions_list(
    ui: &mut Ui,
    ctx: &RegionPanelCtx<'_>,
    intents: &mut Vec<ViewerUiIntent>,
    semantics: &mut SemanticCollector,
) {
    let pal = active_palette(ui.ctx());
    let count = ctx.state.region_entries.len();
    ui.horizontal(|ui| {
        section_heading(ui, "Translation Regions");
        if count > 0 {
            ui.label(
                RichText::new(format!("({count})"))
                    .size(DesignTokens::TEXT_CAPTION)
                    .color(pal.text_muted),
            );
        }
    });
    ui.add_space(4.0);

    if ctx.state.region_entries.is_empty() {
        ui.label(
            RichText::new("No regions drawn on this image yet.")
                .size(DesignTokens::TEXT_CAPTION)
                .color(pal.text_muted),
        );
        return;
    }

    ScrollArea::vertical()
        .id_salt("ocr_regions_list_scroll")
        .max_height(148.0)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (idx, entry) in ctx.state.region_entries.iter().enumerate() {
                let is_sel =
                    ctx.state.selected_region_id.as_deref() == Some(entry.region_id.as_str());
                let fill = if is_sel {
                    pal.accent.gamma_multiply(0.16)
                } else {
                    pal.bg_elevated
                };
                let stroke_col = if is_sel { pal.accent } else { pal.border };
                let row_w = ui.available_width().max(120.0);

                Frame::NONE
                    .fill(fill)
                    .stroke(Stroke::new(1.0, stroke_col))
                    .corner_radius(CornerRadius::same(DesignTokens::RADIUS_SM))
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.set_width((row_w - 14.0).max(80.0));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let actions_w = 22.0 * 3.0 + 4.0 * 3.0;
                            let text_w = (ui.available_width() - actions_w).max(60.0);
                            let coords = format!(
                                "#{} · {}×{}% · {}",
                                idx + 1,
                                (entry.width * 100.0).round() as u32,
                                (entry.height * 100.0).round() as u32,
                                region_entry_preview(entry)
                            );
                            let select_r = ui
                                .allocate_ui_with_layout(
                                    Vec2::new(text_w, 22.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        let lbl = truncated_label(
                                            ui,
                                            RichText::new(coords)
                                                .size(DesignTokens::TEXT_CAPTION)
                                                .color(if is_sel {
                                                    pal.text_primary
                                                } else {
                                                    pal.text_muted
                                                }),
                                            text_w,
                                        );
                                        lbl.interact(egui::Sense::click())
                                    },
                                )
                                .inner;
                            semantics.record_response(
                                format!("ocr-region-row-{}", idx + 1),
                                "button",
                                format!("Select Region #{}", idx + 1),
                                &select_r,
                                is_sel,
                                Some(entry.region_id.clone()),
                            );
                            if select_r.clicked() {
                                intents.push(ViewerUiIntent::Domain(
                                    ViewerCommand::SelectRegionEntry {
                                        region_id: entry.region_id.clone(),
                                    },
                                ));
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    let del_r = toolbar_icon_button(
                                        ui,
                                        Icon::Trash,
                                        false,
                                        true,
                                        "Delete Region",
                                        22.0,
                                    );
                                    if del_r.clicked() {
                                        intents.push(ViewerUiIntent::Domain(
                                            ViewerCommand::RemoveRegionEntry {
                                                region_id: entry.region_id.clone(),
                                            },
                                        ));
                                    }

                                    let retry_r = toolbar_icon_button(
                                        ui,
                                        Icon::Refresh,
                                        false,
                                        true,
                                        "Retry Region",
                                        22.0,
                                    );
                                    if retry_r.clicked() {
                                        intents.push(ViewerUiIntent::RetryRegionEntry(Some(
                                            entry.region_id.clone(),
                                        )));
                                    }

                                    let eye_r = toolbar_icon_button(
                                        ui,
                                        if entry.visible {
                                            Icon::Eye
                                        } else {
                                            Icon::EyeOff
                                        },
                                        entry.visible,
                                        true,
                                        if entry.visible {
                                            "Hide Region Overlay"
                                        } else {
                                            "Show Region Overlay"
                                        },
                                        22.0,
                                    );
                                    if eye_r.clicked() {
                                        intents.push(ViewerUiIntent::Domain(
                                            ViewerCommand::ToggleRegionEntryVisibility {
                                                region_id: entry.region_id.clone(),
                                            },
                                        ));
                                    }
                                },
                            );
                        });
                    });
            }
        });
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
                .find(|p| p.available && p.supports(ViewerRegionOperation::Ocr))
        })
        .or_else(|| catalog.plugins.iter().find(|p| p.available));
    let Some(plugin) = plugin else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for mid in &plugin.models {
        if !out.contains(mid) {
            out.push(mid.clone());
        }
    }
    if let Some(param) = plugin
        .params
        .iter()
        .find(|p| matches!(p.key.as_str(), "model" | "ocr_model"))
    {
        for opt in &param.options {
            if !out.contains(opt) {
                out.push(opt.clone());
            }
        }
    }
    out
}

fn append_extra_lang_options(
    dst: &mut Vec<(String, String)>,
    catalog: Option<&ViewerPluginCatalog>,
    param_key: &str,
) {
    let Some(catalog) = catalog else {
        return;
    };
    for plugin in catalog.plugins.iter().filter(|p| p.available) {
        if let Some(param) = plugin.params.iter().find(|p| p.key == param_key) {
            for opt in &param.options {
                if !opt.is_empty() && !dst.iter().any(|(code, _)| code == opt) {
                    dst.push((opt.clone(), opt.clone()));
                }
            }
        }
    }
}

fn resolve_primary_plugin_id(
    catalog: Option<&ViewerPluginCatalog>,
    preferred: &str,
) -> Option<String> {
    let catalog = catalog?;
    if !preferred.is_empty()
        && let Some(p) = catalog.plugins.iter().find(|p| p.id == preferred)
    {
        return Some(p.id.clone());
    }
    catalog
        .plugins
        .iter()
        .find(|p| p.available)
        .or_else(|| catalog.plugins.first())
        .map(|p| p.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2, Rect, ScrollArea, Vec2};
    use viewer_protocol::{ViewerOcrBlock, ViewerTranslation};

    fn run_panel(
        state: &ViewerState,
        catalog: Option<ViewerPluginCatalog>,
        config: RegionOcrConfig,
        pointer_mode: bool,
    ) -> (Vec<ViewerUiIntent>, SemanticCollector) {
        let ctx = Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 900.0))),
            ..Default::default()
        };
        let mut intents = Vec::new();
        let mut params = std::collections::BTreeMap::new();
        let mut options_menu_open = false;
        let mut semantics = SemanticCollector::new();
        let mut output = ctx.run_ui(raw, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                render_region_panel(
                    ui,
                    RegionPanelCtx {
                        state,
                        catalog: catalog.as_ref(),
                        params: &mut params,
                        config: &config,
                        ocr_pointer_mode: pointer_mode,
                        options_menu_open: &mut options_menu_open,
                    },
                    &mut intents,
                    &mut semantics,
                );
            });
        });
        output.textures_delta.clear();
        (intents, semantics)
    }

    fn click_node(
        ctx: &Context,
        state: &ViewerState,
        catalog: Option<&ViewerPluginCatalog>,
        pointer_mode: bool,
        target_id: &str,
    ) -> Vec<ViewerUiIntent> {
        let mut params = std::collections::BTreeMap::new();
        let mut options_open = false;
        let mut semantics = SemanticCollector::new();
        let mut dummy = Vec::new();
        let config = RegionOcrConfig::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 900.0))),
                ..Default::default()
            },
            |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    render_region_panel(
                        ui,
                        RegionPanelCtx {
                            state,
                            catalog,
                            params: &mut params,
                            config: &config,
                            ocr_pointer_mode: pointer_mode,
                            options_menu_open: &mut options_open,
                        },
                        &mut dummy,
                        &mut semantics,
                    );
                });
            },
        );
        out.textures_delta.clear();
        let rect = semantics
            .nodes()
            .iter()
            .find(|n| n.id == target_id)
            .and_then(|n| n.rect)
            .expect("semantic rect");
        let pos = rect.center();

        let mut intents = Vec::new();
        semantics = SemanticCollector::new();
        let events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 900.0))),
                events,
                ..Default::default()
            },
            |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    render_region_panel(
                        ui,
                        RegionPanelCtx {
                            state,
                            catalog,
                            params: &mut params,
                            config: &config,
                            ocr_pointer_mode: pointer_mode,
                            options_menu_open: &mut options_open,
                        },
                        &mut intents,
                        &mut semantics,
                    );
                });
            },
        );
        out.textures_delta.clear();
        intents
    }

    #[test]
    fn redesigned_panel_exposes_tool_strip_4_config_rows_split_boxes_and_regions() {
        let mut catalog = ViewerPluginCatalog::default();
        catalog.plugins.push(viewer_protocol::ViewerPluginSummary {
            id: "org.photon.fixture.ocr-translate".to_owned(),
            name: "Fixture OCR".to_owned(),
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
            models: vec!["manga-jp-v4".to_owned()],
        });
        let state = ViewerState {
            selected_region_id: Some("region-1".to_owned()),
            region_entries: vec![RegionOverlayEntry {
                region_id: "region-1".to_owned(),
                x: 0.1,
                y: 0.1,
                width: 0.4,
                height: 0.2,
                result: ViewerRegionResult {
                    job_id: "job-1".to_owned(),
                    region_id: "region-1".to_owned(),
                    operation: ViewerRegionOperation::OcrTranslate,
                    ocr_blocks: vec![ViewerOcrBlock {
                        x: 0.12,
                        y: 0.12,
                        width: 0.35,
                        height: 0.15,
                        text: "こんにちは".to_owned(),
                        confidence: 0.96,
                        language: Some("ja".to_owned()),
                    }],
                    translations: vec![ViewerTranslation {
                        block_index: 0,
                        source_text: "こんにちは".to_owned(),
                        translated_text: "Xin chao".to_owned(),
                        source_language: "ja".to_owned(),
                        target_language: "vi".to_owned(),
                    }],
                    source_language: Some("ja".to_owned()),
                    target_language: Some("vi".to_owned()),
                },
                visible: true,
                status: RegionJobStatus::Done,
                error_message: None,
            }],
            ..ViewerState::default()
        };

        // Engine disabled when translate_enabled is false (`-- None --`).
        let (intents_off, sem_off) = run_panel(
            &state,
            Some(catalog.clone()),
            RegionOcrConfig::default(),
            false,
        );
        assert!(intents_off.is_empty());
        let ids: Vec<&str> = sem_off.nodes().iter().map(|n| n.id.as_str()).collect();
        for expected in [
            "btn-ocr-tool-ocr",
            "btn-ocr-tool-pointer",
            "btn-ocr-options",
            "btn-ocr-plugin-settings",
            "select-ocr-model",
            "select-ocr-source-lang",
            "select-ocr-target-lang",
            "select-ocr-engine",
            "btn-ocr-copy-original",
            "btn-ocr-copy-translated",
            "btn-ocr-retry-selected",
            "ocr-region-row-1",
        ] {
            assert!(ids.contains(&expected), "missing {expected}: {ids:?}");
        }
        let engine_off = sem_off
            .nodes()
            .iter()
            .find(|n| n.id == "select-ocr-engine")
            .unwrap();
        assert!(
            !engine_off.enabled,
            "Engine must disable when Target is -- None --"
        );

        // Engine enabled when translate_enabled is true.
        let cfg_on = RegionOcrConfig {
            translate_enabled: true,
            ..Default::default()
        };
        let (_, sem_on) = run_panel(&state, Some(catalog), cfg_on, false);
        let engine_on = sem_on
            .nodes()
            .iter()
            .find(|n| n.id == "select-ocr-engine")
            .unwrap();
        assert!(
            engine_on.enabled,
            "Engine must enable when Target language set"
        );
    }

    #[test]
    fn clicking_region_and_pointer_segments_switch_modes() {
        let ctx = Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let mut catalog = ViewerPluginCatalog::default();
        catalog.plugins.push(viewer_protocol::ViewerPluginSummary {
            id: "org.photon.fixture.ocr".to_owned(),
            name: "OCR".to_owned(),
            version: "0.1.0".to_owned(),
            available: true,
            missing_capabilities: Vec::new(),
            hooks: vec!["viewer.image_region_action.v1".to_owned()],
            operations: vec![ViewerRegionOperation::Ocr],
            params: Vec::new(),
            models: Vec::new(),
        });
        let state = ViewerState::default();

        let intents_region = click_node(&ctx, &state, Some(&catalog), true, "btn-ocr-tool-ocr");
        assert!(intents_region.contains(&ViewerUiIntent::SetOcrPointerMode(false)));
        assert!(
            intents_region.contains(&ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: Some(RegionToolKind::Ocr),
            }))
        );

        let intents_ptr = click_node(&ctx, &state, Some(&catalog), false, "btn-ocr-tool-pointer");
        assert!(intents_ptr.contains(&ViewerUiIntent::SetOcrPointerMode(true)));
        assert!(
            intents_ptr.contains(&ViewerUiIntent::Domain(ViewerCommand::SetRegionTool {
                tool: None,
            }))
        );
    }
}
