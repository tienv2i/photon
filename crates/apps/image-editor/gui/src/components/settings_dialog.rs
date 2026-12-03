//! Modal Settings Dialog for `photon-image-editor` obeying all 7 shared UI Design Rules:
//! - `segmented_control_sized` for 2–3 option groups
//! - `ComboBox` for larger sets (`Display Font`)
//! - `preset_color_dropdown` for `Canvas Background` (`Custom…` opens `color_picker_dialog`)
//! - `dual_list_organizer_with_priority` for customizable Quick Actions with Pin priority
//! - Right-aligned two-column `setting_row` grid with fixed dialog geometry.

use std::sync::{Arc, Mutex};

use comp_egui_kit::{
    AppearanceSectionOptions, ColorPresetOption, CompanionAppField, DEFAULT_SETTINGS_WIDTH,
    DesignTokens, DialogFooterSpec, FontChoice, MinWindowFields, OrganizerHeight, OrganizerItem,
    PluginAvailabilityBadge, PluginManagementEntry, PluginModelDownloadState, PluginModelUiItem,
    PluginParamField, PluginParamKind, PluginParamRule, PluginsTabControllerOutcome, ScrubberSpec,
    SegmentOption, active_palette, appearance_settings_section, collect_settings_semantic_items,
    color_picker_dialog, companion_apps_section, dual_list_organizer_with_priority,
    labeled_scrubber, render_plugin_detail_modal_step, render_plugins_tab_step, section_heading,
    segmented_control_sized, setting_dimensions_row, setting_row, setting_toggle_row,
    settings_dialog,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{CanvasBackgroundMode, EditorConfig, EditorQuickActionId, StartupWindowMode};
use egui::{Context, Id};
use fw_protocol::CompanionAppMode;
use fw_protocol::plugin::{
    CAP_DOCUMENT_META, CAP_FILE_PATH, CAP_IMPORT_LAYER, CAP_INSPECTOR_KV, CAP_OPEN_OUTPUT,
    CAP_PROGRESS_CANCEL, CAP_REGION_SNAPSHOT, CAP_UI_CONTEXT_MENU, CAP_UI_OPTIONS_MENU,
    CAP_UI_QUICK_ACTION, CAP_UI_SIDEBAR_PANEL, PluginTargetApp,
};
use fw_shell::plugin::{ModelDownloadProgress, PluginSettingsHost};

use super::canvas_stage::parse_hex_rgb;
use super::top_bar::quick_action_icon;
use crate::ui_prefs::EditorUiPrefs;

fn editor_plugins_host(ctx: &Context) -> Arc<Mutex<PluginSettingsHost>> {
    let host_id = Id::unique("editor_plugins_settings_host");
    if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<PluginSettingsHost>>>(host_id)) {
        return existing;
    }
    let caps = vec![
        CAP_FILE_PATH.to_owned(),
        CAP_DOCUMENT_META.to_owned(),
        CAP_REGION_SNAPSHOT.to_owned(),
        CAP_IMPORT_LAYER.to_owned(),
        CAP_PROGRESS_CANCEL.to_owned(),
        CAP_OPEN_OUTPUT.to_owned(),
        CAP_INSPECTOR_KV.to_owned(),
        CAP_UI_SIDEBAR_PANEL.to_owned(),
        CAP_UI_QUICK_ACTION.to_owned(),
        CAP_UI_CONTEXT_MENU.to_owned(),
        CAP_UI_OPTIONS_MENU.to_owned(),
    ];
    let profile = fw_storage::Profile::resolve(None, None, "PHOTON_EDITOR")
        .ok()
        .and_then(|p| matches!(p, fw_storage::Profile::Dev).then_some("dev"));
    let host = Arc::new(Mutex::new(PluginSettingsHost::new_for_app(
        profile,
        Some(PluginTargetApp::Editor),
        caps,
    )));
    ctx.data_mut(|d| d.insert_temp(host_id, Arc::clone(&host)));
    host
}

fn plugin_entries_from_host(
    host: &PluginSettingsHost,
) -> (Vec<PluginManagementEntry>, Option<String>, Option<String>) {
    let (rows, rejected, notice) = host.ui_rows();
    let entries = rows
        .into_iter()
        .map(|r| PluginManagementEntry {
            id: r.id,
            name: r.name,
            version: r.version,
            description: r.description,
            hooks_label: r.hooks_label,
            runtime_label: r.runtime_label,
            availability: if r.compatible {
                PluginAvailabilityBadge::Available
            } else {
                PluginAvailabilityBadge::Incompatible
            },
            availability_detail: r.availability_detail,
            enabled: r.enabled,
            removable: r.removable,
            install_path: r.install_path,
            models: r
                .models
                .into_iter()
                .map(|m| PluginModelUiItem {
                    id: m.id,
                    name: m.name,
                    description: m.description,
                    size_bytes: m.size_bytes,
                    url: m.url,
                    installed: m.installed,
                    bytes_on_disk: m.bytes_on_disk,
                    download_state: match m.progress {
                        ModelDownloadProgress::Idle => PluginModelDownloadState::Idle,
                        ModelDownloadProgress::Downloading {
                            downloaded_bytes,
                            total_bytes,
                        } => PluginModelDownloadState::Downloading {
                            downloaded_bytes,
                            total_bytes,
                        },
                        ModelDownloadProgress::Failed(err) => PluginModelDownloadState::Failed(err),
                    },
                })
                .collect(),
            params: r
                .params
                .into_iter()
                .map(|p| {
                    let kind = match p.kind {
                        "bool" => PluginParamKind::Bool,
                        "int" => PluginParamKind::Int,
                        "float" => PluginParamKind::Float,
                        "enum" => PluginParamKind::Enum,
                        "color" => PluginParamKind::Color,
                        "path" => PluginParamKind::Path,
                        "language" => PluginParamKind::Language,
                        _ => PluginParamKind::Text,
                    };
                    PluginParamField::new(p.key, p.label, kind, p.value)
                        .with_options(p.options)
                        .with_option_labels(p.option_labels)
                        .with_default(p.default_value)
                        .with_enabled_rule(p.enabled_when.map(|c| PluginParamRule {
                            key: c.key,
                            equals: c.equals,
                            not_equals: c.not_equals,
                            one_of: c.one_of,
                        }))
                        .with_visible_rule(p.visible_when.map(|c| PluginParamRule {
                            key: c.key,
                            equals: c.equals,
                            not_equals: c.not_equals,
                            one_of: c.one_of,
                        }))
                        .with_show_in_settings(p.show_in_settings)
                })
                .collect(),
            python_bin_override: r.python_bin_override,
            python_packages: r.python_packages,
        })
        .collect();
    (entries, rejected, notice)
}

fn dispatch_plugins_outcome(
    ctx: &Context,
    host: &mut PluginSettingsHost,
    out: &PluginsTabControllerOutcome,
) -> bool {
    let mut changed = false;
    if out.refresh_clicked {
        host.ensure_discovered(true);
    }
    if let Some((ref pid, enabled)) = out.toggled_plugin {
        host.set_enabled(pid, enabled);
        changed = true;
    }
    if let Some(ref pid) = out.remove_plugin {
        if let Err(err) = host.uninstall(pid) {
            host.last_notice = Some(err);
        } else {
            changed = true;
        }
    }
    if let Some((ref pid, ref pairs)) = out.save_plugin_params {
        host.save_param_pairs(pid, pairs.clone());
        host.last_notice = Some(format!("Saved settings for '{pid}'"));
        changed = true;
    }
    if let Some((ref pid, ref mid)) = out.download_model {
        let repaint_ctx = ctx.clone();
        if let Err(err) =
            host.start_model_download(pid, mid, Arc::new(move || repaint_ctx.request_repaint()))
        {
            host.last_notice = Some(err);
        }
    }
    if let Some((ref pid, ref mid)) = out.cancel_model_download {
        host.cancel_model_download(pid, mid);
    }
    if let Some((ref pid, ref mid)) = out.delete_model {
        if let Err(err) = host.delete_model(pid, mid) {
            host.last_notice = Some(err);
        } else {
            changed = true;
        }
    }
    if changed {
        ctx.request_repaint();
    }
    out.install_clicked
}

/// Install a plugin folder chosen via the OS folder picker into the shared user plugins directory.
pub fn apply_picked_plugin_install(ctx: &Context, path: &std::path::Path) -> bool {
    let host_arc = editor_plugins_host(ctx);
    let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
    host.ensure_discovered(false);
    let ok = match host.install_from_path(path) {
        Ok(_) => true,
        Err(err) => {
            host.last_notice = Some(err);
            false
        }
    };
    ctx.request_repaint();
    ok
}

/// Apply a `.ttf`/`.otf` font file picked via OS file chooser into the open Editor Settings draft.
pub fn apply_picked_custom_font_to_draft(ctx: &Context, path: String) {
    let draft_id = Id::unique("editor_settings_draft_state");
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<EditorSettingsDraft>(draft_id) {
            draft.prefs.font_choice = FontChoice::CustomFile;
            draft.prefs.custom_font_path = path;
            d.insert_temp(draft_id, draft);
        }
    });
}

#[derive(Clone)]
struct EditorSettingsDraft {
    prefs: EditorUiPrefs,
    config: EditorConfig,
    custom_rgb: [u8; 3],
}

fn normalized_editor_cfg(prefs: &EditorUiPrefs, cfg: &EditorConfig) -> EditorConfig {
    let mut out = cfg.clone();
    prefs.sync_to_config(&mut out);
    out.sanitized()
}

fn editor_draft_differs_from_live(
    draft: &EditorSettingsDraft,
    live_prefs: &EditorUiPrefs,
    live_cfg: &EditorConfig,
) -> bool {
    let pref_diff = draft.prefs.theme_mode != live_prefs.theme_mode
        || draft.prefs.ui_scale_pct != live_prefs.ui_scale_pct
        || draft.prefs.font_scale_pct != live_prefs.font_scale_pct
        || draft.prefs.font_choice != live_prefs.font_choice
        || draft.prefs.custom_font_path != live_prefs.custom_font_path
        || draft.prefs.use_svg_icons != live_prefs.use_svg_icons
        || draft.prefs.hardware_acceleration != live_prefs.hardware_acceleration
        || draft.prefs.anti_aliasing != live_prefs.anti_aliasing;
    pref_diff
        || normalized_editor_cfg(&draft.prefs, &draft.config)
            != normalized_editor_cfg(live_prefs, live_cfg)
}

fn commit_editor_draft(
    prefs: &mut EditorUiPrefs,
    config: &mut EditorConfig,
    draft: &EditorSettingsDraft,
) {
    prefs.theme_mode = draft.prefs.theme_mode;
    prefs.ui_scale_pct = draft.prefs.ui_scale_pct;
    prefs.font_scale_pct = draft.prefs.font_scale_pct;
    prefs.font_choice = draft.prefs.font_choice;
    prefs.custom_font_path = draft.prefs.custom_font_path.clone();
    prefs.use_svg_icons = draft.prefs.use_svg_icons;
    prefs.hardware_acceleration = draft.prefs.hardware_acceleration;
    prefs.anti_aliasing = draft.prefs.anti_aliasing;
    *config = normalized_editor_cfg(&draft.prefs, &draft.config);
}

const SETTINGS_TABS: [(&str, &str); 5] = [
    ("appearance", "Appearance"),
    ("workspace", "Workspace"),
    ("quick_actions", "Quick Actions"),
    ("performance", "Performance"),
    ("plugins", "Plugins"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCompanionRole {
    Viewer,
    Manager,
}

/// Apply an executable chosen via the OS file picker into the open Editor Settings draft.
pub fn apply_picked_companion_command_to_draft(
    ctx: &Context,
    role: EditorCompanionRole,
    command: String,
) {
    let draft_id = Id::unique("editor_settings_draft_state");
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<EditorSettingsDraft>(draft_id) {
            let slot = match role {
                EditorCompanionRole::Viewer => &mut draft.config.apps.viewer,
                EditorCompanionRole::Manager => &mut draft.config.apps.manager,
            };
            slot.mode = CompanionAppMode::Custom;
            slot.custom_command = Some(command);
            d.insert_temp(draft_id, draft);
        }
    });
}

pub struct EditorSettingsOutcome {
    pub config_changed: bool,
    pub browse_companion_role: Option<EditorCompanionRole>,
    pub browse_custom_font: bool,
    pub browse_install_plugin: bool,
}

pub fn render_editor_settings_dialog(
    ctx: &Context,
    prefs: &mut EditorUiPrefs,
    config: &mut EditorConfig,
    semantics: &mut SemanticCollector,
) -> EditorSettingsOutcome {
    let draft_id = Id::unique("editor_settings_draft_state");
    let picker_open_id = Id::unique("editor_settings_bg_picker_open");
    if !prefs.show_settings_dialog {
        let mut noop = PluginsTabControllerOutcome::default();
        render_plugin_detail_modal_step(ctx, false, &[], &mut noop);
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, false);
            d.remove::<EditorSettingsDraft>(draft_id);
        });
        return EditorSettingsOutcome {
            config_changed: false,
            browse_companion_role: None,
            browse_custom_font: false,
            browse_install_plugin: false,
        };
    }

    let before_prefs = prefs.clone();
    let before_cfg = config.clone();
    let mut draft = ctx
        .data(|d| d.get_temp::<EditorSettingsDraft>(draft_id))
        .unwrap_or_else(|| EditorSettingsDraft {
            prefs: prefs.clone(),
            config: config.clone(),
            custom_rgb: parse_hex_rgb(&config.appearance.canvas_bg_custom).unwrap_or([32, 32, 36]),
        });

    let mut open = prefs.show_settings_dialog;
    let mut tab_idx = prefs.settings_tab;
    let mut browse_companion_role: Option<EditorCompanionRole> = None;
    let mut browse_custom_font = false;
    let mut plugins_out = PluginsTabControllerOutcome::default();
    let (plugin_entries, plugin_rejected, plugin_notice, plugins_active) = {
        let host_arc = editor_plugins_host(ctx);
        let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        let active = tab_idx == 4 || host.registry().is_some();
        if active {
            host.ensure_discovered(false);
            let (entries, rejected, notice) = plugin_entries_from_host(&host);
            (entries, rejected, notice, true)
        } else {
            (Vec::new(), None, None, false)
        }
    };
    if plugins_active {
        render_plugin_detail_modal_step(ctx, true, &plugin_entries, &mut plugins_out);
    }
    let pal = active_palette(ctx);
    let mut custom_picker_open = ctx
        .data(|d| d.get_temp::<bool>(picker_open_id))
        .unwrap_or(false);

    let mut handled_picker_before = false;
    if custom_picker_open {
        let pick_out = color_picker_dialog(
            ctx,
            "editor_settings_canvas_bg_color",
            &mut custom_picker_open,
            &mut draft.custom_rgb,
        );
        if pick_out.applied || pick_out.open {
            let [r, g, b] = pick_out.rgb;
            draft.config.appearance.canvas_bg_mode = CanvasBackgroundMode::Custom;
            draft.config.appearance.canvas_bg_custom = format!("#{r:02X}{g:02X}{b:02X}");
        }
        handled_picker_before = true;
    }

    let mut open_canvas_bg_picker = false;
    let is_dirty = editor_draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    let footer_spec = DialogFooterSpec::restore_ok_cancel_apply(is_dirty);

    let dlg_resp = settings_dialog(
        ctx,
        "Editor Settings",
        DEFAULT_SETTINGS_WIDTH,
        &SETTINGS_TABS,
        &mut tab_idx,
        &mut open,
        &footer_spec,
        |ui, tab| {
            let prefs = &mut draft.prefs;
            let config = &mut draft.config;
            match tab {
                0 => {
                    let presets = [
                        ColorPresetOption {
                            label: "Dark Neutral",
                            swatch_rgb: Some([30, 30, 32]),
                            is_checkerboard: false,
                            is_custom: false,
                        },
                        ColorPresetOption {
                            label: "Charcoal",
                            swatch_rgb: Some([40, 40, 44]),
                            is_checkerboard: false,
                            is_custom: false,
                        },
                        ColorPresetOption {
                            label: "Light Neutral",
                            swatch_rgb: Some([216, 216, 220]),
                            is_checkerboard: false,
                            is_custom: false,
                        },
                        ColorPresetOption {
                            label: "Custom…",
                            swatch_rgb: None,
                            is_checkerboard: false,
                            is_custom: true,
                        },
                    ];
                    let sel = match config.appearance.canvas_bg_mode {
                        CanvasBackgroundMode::DarkNeutral => 0,
                        CanvasBackgroundMode::Charcoal => 1,
                        CanvasBackgroundMode::LightNeutral => 2,
                        CanvasBackgroundMode::Custom => 3,
                    };
                    let custom_rgb =
                        parse_hex_rgb(&config.appearance.canvas_bg_custom).unwrap_or([32, 32, 36]);
                    let mut common = prefs.common_prefs();
                    let app_out = appearance_settings_section(
                        ui,
                        &mut common,
                        &AppearanceSectionOptions {
                            background_label: Some("Canvas Background"),
                            background_presets: &presets,
                            background_selected_idx: sel,
                            background_custom_rgb: custom_rgb,
                            toolbar_icon_size_pt: None,
                            show_gpu_acceleration: true,
                            min_window_spec: Some(MinWindowFields {
                                label: "Min Window Size",
                                width_pt: u32::from(config.workspace.min_width_pt),
                                width_range: 640..=1920,
                                height_pt: u32::from(config.workspace.min_height_pt),
                                height_range: 420..=1440,
                            }),
                        },
                    );
                    prefs.apply_common_prefs(&common);
                    if let Some(idx) = app_out.selected_bg_idx {
                        config.appearance.canvas_bg_mode = match idx {
                            0 => CanvasBackgroundMode::DarkNeutral,
                            1 => CanvasBackgroundMode::Charcoal,
                            2 => CanvasBackgroundMode::LightNeutral,
                            _ => CanvasBackgroundMode::Custom,
                        };
                    }
                    if app_out.open_bg_color_picker {
                        config.appearance.canvas_bg_mode = CanvasBackgroundMode::Custom;
                        open_canvas_bg_picker = true;
                    }
                    if app_out.browse_custom_font {
                        browse_custom_font = true;
                    }
                    if let Some([mw, mh]) = app_out.min_window_size_pt {
                        config.workspace.min_width_pt = mw as u16;
                        config.workspace.min_height_pt = mh as u16;
                    }
                }
                1 => {
                    section_heading(ui, "Workspace Defaults");
                    ui.add_space(6.0);
                    setting_dimensions_row(
                        ui,
                        "Default Canvas Size",
                        &mut config.workspace.default_doc_width,
                        16..=8192,
                        &mut config.workspace.default_doc_height,
                        16..=8192,
                        "px",
                    );

                    let mut grid_sp = config.workspace.grid_spacing_px as f32;
                    labeled_scrubber(
                        ui,
                        &mut grid_sp,
                        &ScrubberSpec {
                            id_salt: "ed_grid_spacing",
                            label: "Grid Spacing",
                            min: 4.0,
                            max: 256.0,
                            default_value: 32.0,
                            step: 4.0,
                            decimals: 0,
                            suffix: " px",
                        },
                    );
                    config.workspace.grid_spacing_px = grid_sp.round() as u32;

                    setting_toggle_row(
                        ui,
                        "Show Rulers on Startup",
                        &mut config.workspace.show_rulers,
                        "",
                    );
                    setting_toggle_row(
                        ui,
                        "Show Guides on Startup",
                        &mut config.workspace.show_guides,
                        "",
                    );
                    setting_toggle_row(
                        ui,
                        "Show Grid on Startup",
                        &mut config.workspace.show_grid,
                        "",
                    );
                    setting_row(ui, "Startup Sizing", |ui, ctrl_w| {
                        let modes = [StartupWindowMode::LastState, StartupWindowMode::Maximize];
                        let segs = [
                            SegmentOption {
                                id: "ed-fit-last",
                                label: "Last State",
                                icon: None,
                                tooltip: "Restore last window size and maximized state",
                            },
                            SegmentOption {
                                id: "ed-fit-max",
                                label: "Maximize",
                                icon: None,
                                tooltip: "Always open window maximized",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == config.workspace.startup_sizing)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            config.workspace.startup_sizing = modes[idx];
                        }
                    });
                    setting_toggle_row(
                        ui,
                        "Remember Panel Layout (ui_state.json)",
                        &mut config.workspace.remember_ui_state,
                        "",
                    );

                    ui.add_space(10.0);
                    section_heading(ui, "Companion Applications");
                    ui.add_space(4.0);
                    let mut vw_idx = config.apps.viewer.mode.as_index();
                    let mut mgr_idx = config.apps.manager.mode.as_index();
                    let clicked = companion_apps_section(
                        ui,
                        &mut [
                            CompanionAppField {
                                id_salt: "editor_app_viewer",
                                label: "Image Viewer",
                                custom_label: "Viewer Command",
                                hint: "feh or command",
                                mode_idx: &mut vw_idx,
                                custom_command: &mut config.apps.viewer.custom_command,
                            },
                            CompanionAppField {
                                id_salt: "editor_app_manager",
                                label: "File / Image Manager",
                                custom_label: "Manager Command",
                                hint: "dolphin --select {path}",
                                mode_idx: &mut mgr_idx,
                                custom_command: &mut config.apps.manager.custom_command,
                            },
                        ],
                    );
                    if clicked == Some(0) {
                        browse_companion_role = Some(EditorCompanionRole::Viewer);
                    } else if clicked == Some(1) {
                        browse_companion_role = Some(EditorCompanionRole::Manager);
                    }
                    config.apps.viewer.mode = CompanionAppMode::from_index(vw_idx);
                    config.apps.manager.mode = CompanionAppMode::from_index(mgr_idx);
                }
                2 => {
                    section_heading(ui, "Quick Actions (Pin Priority & Order)");
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Add Spring items to push trailing buttons right, and Pin priority actions to keep them visible when narrow.",
                        )
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                    ui.add_space(6.0);
                    let all_items: Vec<OrganizerItem<'_>> = EditorQuickActionId::ALL
                        .iter()
                        .map(|&id| OrganizerItem {
                            id: id.short_label(),
                            label: id.short_label(),
                            icon: Some(quick_action_icon(id)),
                            repeatable: matches!(
                                id,
                                EditorQuickActionId::Separator | EditorQuickActionId::Spring
                            ),
                        })
                        .collect();
                    let mut active_indices: Vec<usize> = config
                        .quick_actions
                        .active
                        .iter()
                        .filter_map(|id| EditorQuickActionId::ALL.iter().position(|x| x == id))
                        .collect();
                    let mut pinned_indices: Vec<usize> = config
                        .quick_actions
                        .pinned
                        .iter()
                        .filter_map(|id| EditorQuickActionId::ALL.iter().position(|x| x == id))
                        .collect();

                    if dual_list_organizer_with_priority(
                        ui,
                        "editor_quick_actions_org",
                        "Available",
                        "Active Toolbar",
                        &all_items,
                        &mut active_indices,
                        Some(&mut pinned_indices),
                        OrganizerHeight::Fill,
                    ) {
                        config.quick_actions.active = active_indices
                            .into_iter()
                            .filter_map(|i| EditorQuickActionId::ALL.get(i).copied())
                            .collect();
                        config.quick_actions.pinned = pinned_indices
                            .into_iter()
                            .filter_map(|i| EditorQuickActionId::ALL.get(i).copied())
                            .collect();
                    }
                }
                3 => {
                    section_heading(ui, "Memory & Tile Budgets");
                    ui.add_space(6.0);
                    let mut undo_mib = config.performance.undo_budget_mib as f32;
                    labeled_scrubber(
                        ui,
                        &mut undo_mib,
                        &ScrubberSpec {
                            id_salt: "ed_undo_budget",
                            label: "Undo RAM Budget",
                            min: 16.0,
                            max: 2048.0,
                            default_value: 256.0,
                            step: 16.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.performance.undo_budget_mib = undo_mib.round() as u32;

                    let mut undo_steps = config.performance.undo_max_steps as f32;
                    labeled_scrubber(
                        ui,
                        &mut undo_steps,
                        &ScrubberSpec {
                            id_salt: "ed_undo_steps",
                            label: "Max Undo Steps",
                            min: 4.0,
                            max: 256.0,
                            default_value: 64.0,
                            step: 4.0,
                            decimals: 0,
                            suffix: "",
                        },
                    );
                    config.performance.undo_max_steps = undo_steps.round() as u32;

                    let mut cpu_mib = config.performance.cpu_tile_cache_mib as f32;
                    labeled_scrubber(
                        ui,
                        &mut cpu_mib,
                        &ScrubberSpec {
                            id_salt: "ed_cpu_cache",
                            label: "CPU Tile Cache",
                            min: 16.0,
                            max: 1024.0,
                            default_value: 128.0,
                            step: 16.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.performance.cpu_tile_cache_mib = cpu_mib.round() as u32;

                    let mut gpu_mib = config.performance.gpu_tile_budget_mib as f32;
                    labeled_scrubber(
                        ui,
                        &mut gpu_mib,
                        &ScrubberSpec {
                            id_salt: "ed_gpu_cache",
                            label: "GPU Tile Pool",
                            min: 16.0,
                            max: 512.0,
                            default_value: 96.0,
                            step: 16.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.performance.gpu_tile_budget_mib = gpu_mib.round() as u32;
                }
                4 => {
                    render_plugins_tab_step(
                        ctx,
                        ui,
                        &plugin_entries,
                        plugin_rejected.as_deref(),
                        plugin_notice.as_deref(),
                        false,
                        &mut plugins_out,
                    );
                }
                _ => {}
            }
        },
    );

    if open_canvas_bg_picker {
        custom_picker_open = true;
    }
    if custom_picker_open && dlg_resp.is_open && !handled_picker_before {
        let pick_out = color_picker_dialog(
            ctx,
            "editor_settings_canvas_bg_color",
            &mut custom_picker_open,
            &mut draft.custom_rgb,
        );
        if pick_out.applied || pick_out.open {
            let [r, g, b] = pick_out.rgb;
            draft.config.appearance.canvas_bg_mode = CanvasBackgroundMode::Custom;
            draft.config.appearance.canvas_bg_custom = format!("#{r:02X}{g:02X}{b:02X}");
        }
    }

    prefs.settings_tab = tab_idx;

    if dlg_resp.restore_default_clicked {
        let def_cfg = EditorConfig::default();
        let mut def_prefs = EditorUiPrefs::from_config(&def_cfg);
        def_prefs.show_layers_panel = draft.prefs.show_layers_panel;
        def_prefs.show_history_panel = draft.prefs.show_history_panel;
        def_prefs.right_dock = draft.prefs.right_dock.clone();
        def_prefs.show_settings_dialog = true;
        def_prefs.settings_tab = tab_idx;
        draft.custom_rgb =
            parse_hex_rgb(&def_cfg.appearance.canvas_bg_custom).unwrap_or([32, 32, 36]);
        draft.config = def_cfg;
        draft.prefs = def_prefs;
    }

    let mut config_changed = false;
    let mut is_dirty_after = editor_draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    if dlg_resp.restore_default_clicked || is_dirty_after != is_dirty {
        ctx.request_repaint();
    }
    if dlg_resp.apply_clicked || dlg_resp.ok_clicked {
        commit_editor_draft(prefs, config, &draft);
        config_changed = is_dirty_after;
        is_dirty_after = false;
        ctx.request_repaint();
    }

    if dlg_resp.cancel_clicked || !dlg_resp.is_open {
        prefs.show_settings_dialog = false;
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, false);
            d.remove::<EditorSettingsDraft>(draft_id);
        });
    } else {
        prefs.show_settings_dialog = true;
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, custom_picker_open);
            d.insert_temp(draft_id, draft);
        });
    }

    if prefs.show_settings_dialog {
        let tab_labels: Vec<&str> = SETTINGS_TABS.iter().map(|(_, label)| *label).collect();
        for item in collect_settings_semantic_items(
            "Editor Settings",
            &dlg_resp,
            ctx.content_rect(),
            &tab_labels,
            tab_idx,
            is_dirty_after,
        ) {
            semantics.push_node(
                item.id,
                item.role,
                item.label,
                Some(item.rect),
                item.enabled,
                item.selected,
                item.value,
            );
        }
    }

    let browse_install_plugin = {
        let host_arc = editor_plugins_host(ctx);
        let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        dispatch_plugins_outcome(ctx, &mut host, &plugins_out)
    };

    EditorSettingsOutcome {
        config_changed,
        browse_companion_role,
        browse_custom_font,
        browse_install_plugin,
    }
}
