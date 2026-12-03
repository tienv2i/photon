//! Generic declarative plugin host UI adapters for Viewer (sidebar panels, toolbars,
//! options popovers, canvas context menus, and declarative plugin shortcuts).

use std::collections::BTreeMap;

use comp_egui_kit::{
    Icon, InlineNoticeTone, OwnedPopupMenuEntry, OwnedPopupMenuItem, PluginContextMenuEntryView,
    PluginContextMenuPlacement, PluginContextMenuSections, PluginJobProgress, PluginKvSectionView,
    PluginPanelActionView, PluginPanelOutcome, PluginPanelRegionToolView, PluginPanelSemanticItem,
    PluginPanelViewModel, PluginParamField, PluginParamKind, PluginRegionItemView,
    PluginTextBlockView, PopupMenuOptions, build_plugin_context_menu_sections,
    owned_popup_menu_with_options, render_plugin_panel_body,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{Context, Pos2, Rect, Ui};
use fw_protocol::plugin::{
    HOOK_IMAGE_REGION_ACTION, PluginActionTargetRequirement, PluginActionTrigger,
    PluginContextMenuSpec, PluginContextPlacement, PluginContextTarget, PluginOptionsMenuKind,
    PluginOptionsMenuSpec, PluginOptionsSurface, PluginPanelToolMode,
    PluginParamKind as ProtoParamKind, PluginResultLayout, PluginSidebarPanelSpec, PluginTargetApp,
};
use viewer_protocol::{
    PluginJobStatus, ViewerPluginPanelState, ViewerPluginSummary, ViewerState, ViewerViewMode,
    plugin_contrib_id,
};

use super::ViewerUiIntent;
use super::top_bar::plugin_target_satisfied;

#[derive(Debug, Clone)]
pub struct ViewerPluginPanelDesc {
    pub unique_id: String,
    pub plugin_id: String,
    pub description: String,
    pub panel: PluginSidebarPanelSpec,
    pub summary: ViewerPluginSummary,
}

#[derive(Debug, Clone)]
pub struct ViewerPluginContextItem {
    pub unique_id: String,
    pub plugin_id: String,
    pub spec: PluginContextMenuSpec,
    pub active: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct ViewerPluginOptionsItem {
    pub unique_id: String,
    pub plugin_id: String,
    pub spec: PluginOptionsMenuSpec,
    pub active: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct OwnedPluginRegionTool {
    pub plugin_id: String,
    pub panel_id: String,
    pub panel_unique_id: String,
    pub action_id: String,
    pub hook: Option<String>,
    pub pointer_mode: bool,
    pub fit_text_to_box: bool,
    pub params: BTreeMap<String, serde_json::Value>,
}

pub fn collect_sidebar_plugin_panels(state: &ViewerState) -> Vec<ViewerPluginPanelDesc> {
    let Some(catalog) = state.plugin_catalog.as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for plugin in catalog.available_plugins() {
        for panel in &plugin.contributions.sidebar_panels {
            if !panel.apps.is_empty() && !panel.apps.contains(&PluginTargetApp::Viewer) {
                continue;
            }
            out.push(ViewerPluginPanelDesc {
                unique_id: plugin_contrib_id(&plugin.id, &panel.id),
                plugin_id: plugin.id.clone(),
                description: plugin.description.clone(),
                panel: panel.clone(),
                summary: plugin.clone(),
            });
        }
    }
    out
}

pub fn collect_plugin_context_menus(
    state: &ViewerState,
    open_panels: &[String],
) -> Vec<ViewerPluginContextItem> {
    let Some(catalog) = state.plugin_catalog.as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for plugin in catalog.available_plugins() {
        for item in &plugin.contributions.context_menus {
            if !item.apps.is_empty() && !item.apps.contains(&PluginTargetApp::Viewer) {
                continue;
            }
            if !item.targets.is_empty()
                && !item.targets.contains(&PluginContextTarget::ViewerCanvas)
            {
                continue;
            }
            let target_panel_unique_id = match &item.trigger {
                PluginActionTrigger::TogglePanel { panel_id } => {
                    Some(plugin_contrib_id(&plugin.id, panel_id))
                }
                _ => None,
            };
            let active = target_panel_unique_id
                .as_ref()
                .is_some_and(|puid| open_panels.iter().any(|open| open == puid));
            out.push(ViewerPluginContextItem {
                unique_id: plugin_contrib_id(&plugin.id, &item.id),
                plugin_id: plugin.id.clone(),
                spec: item.clone(),
                active,
                enabled: plugin_target_satisfied(state, item.requires_target),
            });
        }
    }
    out
}

pub fn build_viewer_plugin_context_menu_sections(
    items: &[ViewerPluginContextItem],
) -> PluginContextMenuSections {
    let views: Vec<PluginContextMenuEntryView<'_>> = items
        .iter()
        .map(|item| PluginContextMenuEntryView {
            id: item.unique_id.as_str(),
            label: item.spec.label.as_str(),
            shortcut: item.spec.shortcut.as_deref(),
            icon: item.spec.icon.as_deref().and_then(Icon::from_token),
            enabled: item.enabled,
            active: item.active,
            placement: match item.spec.placement {
                PluginContextPlacement::QuickAction => PluginContextMenuPlacement::QuickAction,
                PluginContextPlacement::PluginsSubmenu => {
                    PluginContextMenuPlacement::PluginsSubmenu
                }
            },
            submenu: item.spec.submenu.as_deref(),
        })
        .collect();
    build_plugin_context_menu_sections(&views)
}

pub fn collect_plugin_options_menus(
    state: &ViewerState,
    surface: &PluginOptionsSurface,
    open_panels: &[String],
) -> Vec<ViewerPluginOptionsItem> {
    let Some(catalog) = state.plugin_catalog.as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for plugin in catalog.available_plugins() {
        let effective = plugin.effective_params();
        for item in &plugin.contributions.options_menus {
            if !item.apps.is_empty() && !item.apps.contains(&PluginTargetApp::Viewer) {
                continue;
            }
            if !item.surfaces.contains(surface) {
                continue;
            }
            let (active, enabled) = match &item.kind {
                PluginOptionsMenuKind::ToggleParam { param_key } => (
                    effective
                        .get(param_key)
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    true,
                ),
                PluginOptionsMenuKind::SelectParam { param_key, value } => {
                    (effective.get(param_key) == Some(value), true)
                }
                PluginOptionsMenuKind::TogglePanel { panel_id } => {
                    let puid = plugin_contrib_id(&plugin.id, panel_id);
                    (open_panels.iter().any(|open| open == &puid), true)
                }
                PluginOptionsMenuKind::RunAction { .. }
                | PluginOptionsMenuKind::OpenActionDialog { .. } => (
                    false,
                    plugin_target_satisfied(state, PluginActionTargetRequirement::ActiveFile),
                ),
                PluginOptionsMenuKind::OpenPluginSettings => (false, true),
            };
            out.push(ViewerPluginOptionsItem {
                unique_id: plugin_contrib_id(&plugin.id, &item.id),
                plugin_id: plugin.id.clone(),
                spec: item.clone(),
                active,
                enabled,
            });
        }
    }
    out
}

pub fn trigger_to_intent(
    plugin_id: &str,
    default_action_id: &str,
    trigger: &PluginActionTrigger,
) -> ViewerUiIntent {
    match trigger {
        PluginActionTrigger::TogglePanel { panel_id } => {
            ViewerUiIntent::TogglePluginPanel(plugin_contrib_id(plugin_id, panel_id))
        }
        PluginActionTrigger::RunAction { action_id, hook }
        | PluginActionTrigger::OpenActionDialog {
            action_id, hook, ..
        } => ViewerUiIntent::InvokePluginQuickAction {
            plugin_id: plugin_id.to_owned(),
            action_id: if action_id.is_empty() {
                default_action_id.to_owned()
            } else {
                action_id.clone()
            },
            hook: hook.clone(),
            panel_id: None,
        },
        PluginActionTrigger::OpenSettings => {
            ViewerUiIntent::OpenPluginSettings(Some(plugin_id.to_owned()))
        }
    }
}

pub fn options_item_to_intent(
    state: &ViewerState,
    item: &ViewerPluginOptionsItem,
) -> Option<ViewerUiIntent> {
    let summary = state
        .plugin_catalog
        .as_ref()
        .and_then(|c| c.find(&item.plugin_id))?;
    let effective = summary.effective_params();
    match &item.spec.kind {
        PluginOptionsMenuKind::ToggleParam { param_key } => {
            let cur = effective
                .get(param_key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let mut params = BTreeMap::new();
            params.insert(param_key.clone(), serde_json::Value::Bool(!cur));
            Some(ViewerUiIntent::UpdatePluginParams {
                plugin_id: item.plugin_id.clone(),
                params,
                cancel_active: false,
            })
        }
        PluginOptionsMenuKind::SelectParam { param_key, value } => {
            let mut params = BTreeMap::new();
            params.insert(param_key.clone(), value.clone());
            Some(ViewerUiIntent::UpdatePluginParams {
                plugin_id: item.plugin_id.clone(),
                params,
                cancel_active: false,
            })
        }
        PluginOptionsMenuKind::TogglePanel { panel_id } => Some(ViewerUiIntent::TogglePluginPanel(
            plugin_contrib_id(&item.plugin_id, panel_id),
        )),
        PluginOptionsMenuKind::RunAction { action_id, hook }
        | PluginOptionsMenuKind::OpenActionDialog {
            action_id, hook, ..
        } => Some(ViewerUiIntent::InvokePluginQuickAction {
            plugin_id: item.plugin_id.clone(),
            action_id: action_id.clone(),
            hook: hook.clone(),
            panel_id: None,
        }),
        PluginOptionsMenuKind::OpenPluginSettings => Some(ViewerUiIntent::OpenPluginSettings(
            Some(item.plugin_id.clone()),
        )),
    }
}

/// Match a human shortcut token (e.g. `"T"`) against any enabled Viewer plugin contribution.
pub fn find_plugin_shortcut_intent(state: &ViewerState, shortcut: &str) -> Option<ViewerUiIntent> {
    let catalog = state.plugin_catalog.as_ref()?;
    let target = shortcut.trim();
    for plugin in catalog.available_plugins() {
        for qa in &plugin.contributions.quick_actions {
            if (!qa.apps.is_empty() && !qa.apps.contains(&PluginTargetApp::Viewer))
                || qa
                    .shortcut
                    .as_deref()
                    .is_none_or(|s| !s.trim().eq_ignore_ascii_case(target))
            {
                continue;
            }
            return Some(trigger_to_intent(&plugin.id, &qa.id, &qa.trigger));
        }
        for cm in &plugin.contributions.context_menus {
            if (!cm.apps.is_empty() && !cm.apps.contains(&PluginTargetApp::Viewer))
                || cm
                    .shortcut
                    .as_deref()
                    .is_none_or(|s| !s.trim().eq_ignore_ascii_case(target))
            {
                continue;
            }
            return Some(trigger_to_intent(&plugin.id, &cm.id, &cm.trigger));
        }
    }
    None
}

/// Resolve the currently active plugin region-selection tool (used by canvas stage & overlay).
pub fn resolve_active_region_tool(
    state: &ViewerState,
    open_panels: &[String],
) -> Option<OwnedPluginRegionTool> {
    let catalog = state.plugin_catalog.as_ref()?;
    let candidate_uid = state
        .region_tool
        .panel_unique_id()
        .or(state.active_region_panel_id.as_deref())
        .map(str::to_owned)
        .or_else(|| {
            open_panels.iter().rev().find_map(|uid| {
                let (_, panel) = catalog.find_panel(uid)?;
                (panel.tool_mode == PluginPanelToolMode::RegionSelect).then(|| uid.clone())
            })
        })?;
    let (summary, panel) = catalog.find_panel(&candidate_uid)?;
    if panel.tool_mode != PluginPanelToolMode::RegionSelect {
        return None;
    }
    let panel_runtime = state.plugin_panels.get(&candidate_uid);
    let pointer_mode = if let Some(rt) = panel_runtime {
        rt.pointer_mode
    } else {
        !state.region_tool.is_capturing() && !open_panels.iter().any(|p| p == &candidate_uid)
    };
    let fit_text_to_box = panel
        .region_labels
        .as_ref()
        .and_then(|l| l.fit_text_param.as_deref())
        .is_none_or(|key| summary.param_bool(key, true));
    let action_id = panel
        .region_action_id
        .as_deref()
        .unwrap_or("run")
        .to_owned();
    let hook = panel
        .actions
        .iter()
        .find(|a| a.id == action_id)
        .and_then(|a| a.hook.clone())
        .or_else(|| Some(HOOK_IMAGE_REGION_ACTION.to_owned()));

    Some(OwnedPluginRegionTool {
        plugin_id: summary.id.clone(),
        panel_id: panel.id.clone(),
        panel_unique_id: candidate_uid,
        action_id,
        hook,
        pointer_mode,
        fit_text_to_box,
        params: summary.effective_params(),
    })
}

pub fn active_job_stage_label(panel_state: Option<&ViewerPluginPanelState>) -> String {
    match panel_state.and_then(|p| p.active_job.as_ref()) {
        Some(PluginJobStatus::Running { stage, .. }) => stage.clone(),
        Some(PluginJobStatus::Queued) => "queued".to_owned(),
        Some(PluginJobStatus::Done) => "done".to_owned(),
        Some(PluginJobStatus::Cancelled) => "cancelled".to_owned(),
        Some(PluginJobStatus::Failed { .. }) => "failed".to_owned(),
        None => "idle".to_owned(),
    }
}

fn param_scalar_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

pub fn render_plugin_panel_contents(
    ui: &mut Ui,
    state: &ViewerState,
    desc: &ViewerPluginPanelDesc,
    panel_state: Option<&ViewerPluginPanelState>,
    options_open: bool,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ViewerUiIntent>,
) {
    let effective = desc.summary.effective_params();
    let mut fields: Vec<PluginParamField> = desc
        .panel
        .param_keys
        .iter()
        .filter_map(|key| desc.summary.params.iter().find(|p| &p.key == key))
        .map(|spec| {
            let kind = match spec.kind {
                ProtoParamKind::Bool => PluginParamKind::Bool,
                ProtoParamKind::Int => PluginParamKind::Int,
                ProtoParamKind::Float => PluginParamKind::Float,
                ProtoParamKind::Enum => PluginParamKind::Enum,
                ProtoParamKind::Color => PluginParamKind::Color,
                ProtoParamKind::Path => PluginParamKind::Path,
                ProtoParamKind::Language => PluginParamKind::Language,
                ProtoParamKind::Text => PluginParamKind::Text,
            };
            let current_val = effective
                .get(&spec.key)
                .cloned()
                .or_else(|| spec.default.clone())
                .unwrap_or(serde_json::Value::Null);
            let enabled = spec
                .enabled_when
                .as_ref()
                .is_none_or(|cond| cond.matches(&effective));
            let visible = spec
                .visible_when
                .as_ref()
                .is_none_or(|cond| cond.matches(&effective));
            let swap_enabled = spec.swap_with.as_deref().is_some_and(|other| {
                let this_val = effective.get(&spec.key).and_then(|v| v.as_str());
                let other_val = effective.get(other).and_then(|v| v.as_str());
                let other_enabled = desc
                    .summary
                    .params
                    .iter()
                    .find(|p| p.key == other)
                    .is_some_and(|p| {
                        p.enabled_when
                            .as_ref()
                            .is_none_or(|c| c.matches(&effective))
                    });
                enabled
                    && other_enabled
                    && this_val.is_some_and(|s| !s.is_empty() && s != "auto" && s != "none")
                    && other_val.is_some_and(|s| !s.is_empty() && s != "auto" && s != "none")
            });
            PluginParamField::new(
                spec.key.clone(),
                spec.label.clone(),
                kind,
                param_scalar_to_string(&current_val),
            )
            .with_options(spec.options.clone())
            .with_option_labels(spec.option_labels.clone())
            .with_default(
                spec.default
                    .as_ref()
                    .map(param_scalar_to_string)
                    .unwrap_or_default(),
            )
            .with_enabled(enabled)
            .with_visible(visible)
            .with_swap_with(spec.swap_with.clone(), swap_enabled)
        })
        .collect();

    let actions: Vec<PluginPanelActionView> = desc
        .panel
        .actions
        .iter()
        .map(|act| PluginPanelActionView {
            id: act.id.clone(),
            label: act.label.clone(),
            icon: act.icon.as_deref().and_then(Icon::from_token),
            primary: act.primary,
            enabled: plugin_target_satisfied(state, act.requires_target),
        })
        .collect();

    let active_job = panel_state.and_then(|p| match &p.active_job {
        Some(PluginJobStatus::Queued) => Some(PluginJobProgress {
            stage: "Queued".to_owned(),
            message: "Starting plugin job...".to_owned(),
            percent: None,
        }),
        Some(PluginJobStatus::Running {
            stage,
            message,
            percent,
        }) => Some(PluginJobProgress {
            stage: stage.clone(),
            message: message.clone(),
            percent: *percent,
        }),
        _ => None,
    });

    let notice = panel_state.and_then(|p| {
        p.notice.as_ref().map(|n| {
            let tone = match n.tone {
                fw_protocol::plugin::PluginNoticeTone::Info
                | fw_protocol::plugin::PluginNoticeTone::Success => InlineNoticeTone::Info,
                fw_protocol::plugin::PluginNoticeTone::Warning => InlineNoticeTone::Warning,
                fw_protocol::plugin::PluginNoticeTone::Error => InlineNoticeTone::Danger,
            };
            (n.message.clone(), tone)
        })
    });

    let kv_sections: Vec<PluginKvSectionView> = panel_state
        .map(|p| {
            p.kv_sections
                .iter()
                .map(|sec| PluginKvSectionView {
                    title: sec.title.clone(),
                    rows: sec
                        .rows
                        .iter()
                        .map(|r| (r.key.clone(), r.value.clone()))
                        .collect(),
                })
                .collect()
        })
        .unwrap_or_default();

    let text_blocks: Vec<PluginTextBlockView> = panel_state
        .map(|p| {
            p.text_blocks
                .iter()
                .map(|blk| PluginTextBlockView {
                    title: blk.title.clone(),
                    text: blk.text.clone(),
                    copyable: blk.copyable,
                })
                .collect()
        })
        .unwrap_or_default();

    let mut open_paths = panel_state
        .map(|p| p.open_paths.clone())
        .unwrap_or_default();
    if let Some(preview) = panel_state.and_then(|p| p.preview_image.as_ref()) {
        let preview_str = preview.path.to_string_lossy().into_owned();
        if !preview_str.trim().is_empty() && !open_paths.iter().any(|p| p == &preview_str) {
            open_paths.insert(0, preview_str);
        }
    }

    let region_tool = if desc.panel.tool_mode == PluginPanelToolMode::RegionSelect
        || matches!(
            desc.panel.result_layout,
            PluginResultLayout::RegionOverlays | PluginResultLayout::SplitTextPair
        ) {
        let can_arm = state.view_mode == ViewerViewMode::Single && state.current_path.is_some();
        let pointer_mode = panel_state.is_some_and(|p| p.pointer_mode);
        let status_text = match panel_state.and_then(|p| p.active_job.as_ref()) {
            Some(PluginJobStatus::Queued) => "Queued plugin job...".to_owned(),
            Some(PluginJobStatus::Running {
                stage,
                message,
                percent,
            }) => {
                if let Some(pct) = percent {
                    format!("{stage} ({pct:.0}%): {message}")
                } else {
                    format!("{stage}: {message}")
                }
            }
            Some(PluginJobStatus::Failed { message, .. }) => format!("Error: {message}"),
            _ if !can_arm => "Open an image first.".to_owned(),
            _ => String::new(),
        };

        let labels = desc.panel.region_labels.clone().unwrap_or_default();
        let regions = panel_state.map(|p| p.regions.as_slice()).unwrap_or(&[]);
        let selected_id = panel_state.and_then(|p| p.selected_region_id.as_deref());
        let selected_entry = selected_id
            .and_then(|rid| regions.iter().find(|r| r.region_id == rid))
            .or_else(|| regions.last());
        let selected_res = selected_entry.and_then(|r| r.result.as_ref());

        let source_text = selected_res
            .map(|r| {
                r.ocr_blocks
                    .iter()
                    .map(|b| b.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let target_text = selected_res
            .map(|r| {
                r.translations
                    .iter()
                    .map(|t| t.translated_text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let source_meta = selected_res
            .and_then(|r| r.source_language.as_deref())
            .filter(|s| !s.is_empty())
            .map(|s| format!("({s})"))
            .unwrap_or_default();
        let target_meta = selected_res
            .and_then(|r| r.target_language.as_deref())
            .filter(|s| !s.is_empty())
            .map(|s| format!("({s})"))
            .unwrap_or_default();

        let secondary_param_disabled = fields
            .iter()
            .filter(|f| matches!(f.kind, PluginParamKind::Language))
            .nth(1)
            .is_some_and(|f| !f.enabled);
        let has_secondary_text = selected_res.is_some_and(|r| !r.translations.is_empty());

        let region_views = regions
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let preview = match (&entry.status, &entry.result, &entry.error_message) {
                    (PluginJobStatus::Queued, _, _) => "Queued...".to_owned(),
                    (PluginJobStatus::Running { stage, .. }, _, _) => stage.clone(),
                    (PluginJobStatus::Failed { .. }, _, Some(msg)) => msg.clone(),
                    (_, Some(res), _) => res
                        .translations
                        .first()
                        .map(|t| t.translated_text.clone())
                        .or_else(|| res.ocr_blocks.first().map(|b| b.text.clone()))
                        .unwrap_or_else(|| "Empty result".to_owned()),
                    _ => format!(
                        "{}%×{}%",
                        (entry.width * 100.0).round() as u32,
                        (entry.height * 100.0).round() as u32
                    ),
                };
                PluginRegionItemView {
                    id: entry.region_id.clone(),
                    label: format!("#{}", idx + 1),
                    preview,
                    selected: selected_entry.is_some_and(|s| s.region_id == entry.region_id),
                    visible: entry.visible,
                }
            })
            .collect::<Vec<_>>();

        Some(PluginPanelRegionToolView {
            enabled: desc.summary.available,
            pointer_mode,
            can_arm,
            status_text,
            source_title: labels.source_title.unwrap_or_else(|| "Source".to_owned()),
            source_meta,
            source_text,
            source_placeholder: labels
                .source_placeholder
                .unwrap_or_else(|| "No source output yet.".to_owned()),
            target_title: labels.target_title.unwrap_or_else(|| "Output".to_owned()),
            target_meta,
            target_text,
            target_placeholder: labels
                .target_placeholder
                .unwrap_or_else(|| "No secondary output yet.".to_owned()),
            regions_title: labels.regions_title.unwrap_or_else(|| "Regions".to_owned()),
            regions: region_views,
            can_retry_selected: selected_entry.is_some(),
            has_clearable_regions: !regions.is_empty(),
            target_disabled: secondary_param_disabled && !has_secondary_text,
        })
    } else {
        None
    };

    let vm = PluginPanelViewModel {
        plugin_id: desc.plugin_id.clone(),
        panel_id: desc.panel.id.clone(),
        description: desc.description.clone(),
        has_options: desc.panel.has_options,
        options_open,
        actions,
        active_job,
        notice,
        kv_sections,
        text_blocks,
        open_paths,
        region_tool,
    };

    let mut sem_items: Vec<PluginPanelSemanticItem> = Vec::new();
    let outcome: PluginPanelOutcome =
        render_plugin_panel_body(ui, &vm, &mut fields, &mut sem_items);
    for item in sem_items {
        semantics.push(ViewportSemanticNode {
            id: item.id,
            role: item.role.to_owned(),
            label: item.label,
            rect: Some(item.rect),
            enabled: item.enabled,
            selected: item.selected,
            visible: true,
            value: item.value,
        });
    }

    if outcome.open_settings_clicked {
        intents.push(ViewerUiIntent::OpenPluginSettings(Some(
            desc.plugin_id.clone(),
        )));
    }
    if outcome.options_clicked
        && let Some(rect) = outcome.options_button_rect
    {
        intents.push(ViewerUiIntent::TogglePluginPanelOptions {
            unique_id: desc.unique_id.clone(),
            anchor: Pos2::new(rect.left(), rect.bottom() + 4.0),
            button_rect: rect,
        });
    }
    if let Some((key, value)) = outcome.changed_param {
        let mut params = BTreeMap::new();
        params.insert(key, value);
        intents.push(ViewerUiIntent::UpdatePluginParams {
            plugin_id: desc.plugin_id.clone(),
            params,
            cancel_active: false,
        });
    }
    if let Some((key_a, key_b)) = outcome.swap_params {
        let val_a = effective.get(&key_a).cloned();
        let val_b = effective.get(&key_b).cloned();
        if let (Some(a), Some(b)) = (val_a, val_b) {
            let mut params = BTreeMap::new();
            params.insert(key_a, b);
            params.insert(key_b, a);
            intents.push(ViewerUiIntent::UpdatePluginParams {
                plugin_id: desc.plugin_id.clone(),
                params,
                cancel_active: false,
            });
        }
    }
    if let Some(pointer_mode) = outcome.tool_mode_toggled {
        intents.push(ViewerUiIntent::SetPluginPanelToolMode {
            unique_id: desc.unique_id.clone(),
            pointer_mode,
        });
    }
    if let Some(action_id) = outcome.clicked_action_id {
        let hook = desc
            .panel
            .actions
            .iter()
            .find(|a| a.id == action_id)
            .and_then(|a| a.hook.clone());
        intents.push(ViewerUiIntent::InvokePluginQuickAction {
            plugin_id: desc.plugin_id.clone(),
            action_id,
            hook,
            panel_id: Some(desc.panel.id.clone()),
        });
    }
    if outcome.cancel_job_clicked {
        intents.push(ViewerUiIntent::Domain(
            viewer_protocol::ViewerCommand::CancelPluginJob {
                job_id: None,
                plugin_id: Some(desc.plugin_id.clone()),
            },
        ));
    }
    if let Some(text) = outcome.copy_text_clicked {
        intents.push(ViewerUiIntent::CopyText(text));
    }
    if let Some(path) = outcome.open_path_clicked {
        intents.push(ViewerUiIntent::OpenPluginOutputPath(path));
    }
    if let Some(region_id) = outcome.region_selected {
        intents.push(ViewerUiIntent::Domain(
            viewer_protocol::ViewerCommand::SelectPluginRegion {
                panel_unique_id: desc.unique_id.clone(),
                region_id,
            },
        ));
    }
    if let Some(region_id) = outcome.region_toggled_visibility {
        intents.push(ViewerUiIntent::Domain(
            viewer_protocol::ViewerCommand::TogglePluginRegionVisibility {
                panel_unique_id: desc.unique_id.clone(),
                region_id,
            },
        ));
    }
    if let Some(region_id) = outcome.region_retry {
        intents.push(ViewerUiIntent::RetryPluginRegion {
            panel_unique_id: desc.unique_id.clone(),
            region_id: Some(region_id),
        });
    }
    if let Some(region_id) = outcome.region_delete {
        intents.push(ViewerUiIntent::Domain(
            viewer_protocol::ViewerCommand::RemovePluginRegion {
                panel_unique_id: desc.unique_id.clone(),
                region_id,
            },
        ));
    }
    if outcome.region_clear_all {
        intents.push(ViewerUiIntent::Domain(
            viewer_protocol::ViewerCommand::ClearPluginPanelResults {
                panel_unique_id: desc.unique_id.clone(),
            },
        ));
    }
}

pub struct PluginOptionsPopoverCtx<'a> {
    pub state: &'a ViewerState,
    pub desc: &'a ViewerPluginPanelDesc,
    pub anchor: Pos2,
    pub trigger_rect: Option<Rect>,
    pub open_panels: &'a [String],
    pub open: &'a mut bool,
    pub semantics: &'a mut SemanticCollector,
    pub intents: &'a mut Vec<ViewerUiIntent>,
}

pub fn render_plugin_options_popover(ctx: &Context, args: PluginOptionsPopoverCtx<'_>) {
    let PluginOptionsPopoverCtx {
        state,
        desc,
        anchor,
        trigger_rect,
        open_panels,
        open,
        semantics,
        intents,
    } = args;
    let surface = PluginOptionsSurface::PanelOptions {
        panel_id: desc.panel.id.clone(),
    };
    let items = collect_plugin_options_menus(state, &surface, open_panels);
    if items.is_empty() {
        *open = false;
        return;
    }
    let mut entries = Vec::new();
    for item in &items {
        if item.spec.separator_before && !entries.is_empty() {
            entries.push(OwnedPopupMenuEntry::Separator);
        }
        let mut row = OwnedPopupMenuItem::new(&item.unique_id, &item.spec.label)
            .with_enabled(item.enabled)
            .with_danger(item.spec.danger)
            .with_active(item.active);
        if let Some(shortcut) = &item.spec.shortcut {
            row = row.with_shortcut(shortcut);
        }
        row.icon = item.spec.icon.as_deref().and_then(Icon::from_token);
        entries.push(OwnedPopupMenuEntry::item(row));
    }
    let id_salt = format!("viewer_plugin_panel_opts_{}", desc.unique_id);
    let out = owned_popup_menu_with_options(
        ctx,
        &id_salt,
        anchor,
        &entries,
        open,
        PopupMenuOptions {
            trigger_rect,
            trailing_check: true,
            stay_open_ids: &[],
        },
    );
    for (id, rect) in &out.item_rects {
        if let Some(item) = items.iter().find(|i| &i.unique_id == id) {
            semantics.push(ViewportSemanticNode {
                id: id.clone(),
                role: "menuitem".to_owned(),
                label: item.spec.label.clone(),
                rect: Some(*rect),
                enabled: item.enabled,
                selected: item.active,
                visible: true,
                value: None,
            });
        }
    }
    if let Some(clicked_id) = out.clicked_id
        && let Some(item) = items.iter().find(|i| i.unique_id == clicked_id)
        && let Some(intent) = options_item_to_intent(state, item)
    {
        intents.push(intent);
    }
}
