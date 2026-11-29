//! Modal Settings Dialog for `photon-image-editor` obeying all 7 shared UI Design Rules:
//! - `segmented_control_sized` for 2–3 option groups
//! - `ComboBox` for larger sets (`Display Font`)
//! - `preset_color_dropdown` for `Canvas Background` (`Custom…` opens `color_picker_dialog`)
//! - `dual_list_organizer_with_priority` for customizable Quick Actions with Pin priority
//! - Right-aligned two-column `setting_row` grid with fixed dialog geometry.

use comp_egui_kit::{
    AntiAliasingMode, ColorPresetOption, DesignTokens, DialogAction, DialogFooterSpec,
    FONT_SCALE_PCT_MAX, FONT_SCALE_PCT_MIN, FontChoice, OrganizerItem, ScrubberSpec, SegmentOption,
    ThemeMode, UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN, color_picker_dialog,
    dual_list_organizer_with_priority, labeled_scrubber, preset_color_dropdown, section_heading,
    segmented_control_sized, setting_companion_app_row, setting_dimensions_row, setting_row,
    setting_toggle_row, settings_dialog,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use editor_protocol::{CanvasBackgroundMode, EditorConfig, EditorQuickActionId};
use egui::{ComboBox, Context, Id};
use fw_protocol::CompanionAppMode;

use super::canvas_stage::parse_hex_rgb;
use super::push_semantic;
use super::top_bar::quick_action_icon;
use crate::ui_prefs::EditorUiPrefs;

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

const SETTINGS_TABS: [(&str, &str); 4] = [
    ("appearance", "Appearance"),
    ("workspace", "Workspace"),
    ("quick_actions", "Quick Actions"),
    ("performance", "Performance"),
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
    pub open_canvas_bg_picker: bool,
    pub browse_companion_role: Option<EditorCompanionRole>,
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
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, false);
            d.remove::<EditorSettingsDraft>(draft_id);
        });
        return EditorSettingsOutcome {
            config_changed: false,
            open_canvas_bg_picker: false,
            browse_companion_role: None,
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
        510.0,
        &SETTINGS_TABS,
        &mut tab_idx,
        &mut open,
        &footer_spec,
        |ui, tab| {
            let prefs = &mut draft.prefs;
            let config = &mut draft.config;
            match tab {
                0 => {
                    section_heading(ui, "Appearance");
                    ui.add_space(6.0);
                    setting_row(ui, "Theme", |ui, ctrl_w| {
                        let modes = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];
                        let segs = [
                            SegmentOption {
                                id: "ed-theme-dark",
                                label: "Dark",
                                icon: None,
                                tooltip: "Studio Dark",
                            },
                            SegmentOption {
                                id: "ed-theme-light",
                                label: "Light",
                                icon: None,
                                tooltip: "Studio Light",
                            },
                            SegmentOption {
                                id: "ed-theme-system",
                                label: "System",
                                icon: None,
                                tooltip: "Follow OS preference",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == prefs.theme_mode)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(i) = out.clicked_index {
                            prefs.theme_mode = modes[i];
                        }
                    });

                    setting_row(ui, "Display Font", |ui, ctrl_w| {
                        ComboBox::from_id_salt("editor_font_choice")
                            .selected_text(prefs.font_choice.label())
                            .width(ctrl_w)
                            .show_ui(ui, |ui| {
                                for choice in FontChoice::ALL {
                                    ui.selectable_value(
                                        &mut prefs.font_choice,
                                        choice,
                                        choice.label(),
                                    );
                                }
                            });
                    });

                    setting_row(ui, "Canvas Background", |ui, ctrl_w| {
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
                        let custom_rgb = parse_hex_rgb(&config.appearance.canvas_bg_custom)
                            .unwrap_or([32, 32, 36]);
                        let out = preset_color_dropdown(
                            ui,
                            "editor_canvas_bg_dd",
                            &presets,
                            sel,
                            custom_rgb,
                            ctrl_w,
                        );
                        if let Some(idx) = out.selected_index {
                            config.appearance.canvas_bg_mode = match idx {
                                0 => CanvasBackgroundMode::DarkNeutral,
                                1 => CanvasBackgroundMode::Charcoal,
                                2 => CanvasBackgroundMode::LightNeutral,
                                _ => CanvasBackgroundMode::Custom,
                            };
                        }
                        if out.open_custom_picker {
                            config.appearance.canvas_bg_mode = CanvasBackgroundMode::Custom;
                            open_canvas_bg_picker = true;
                        }
                    });

                    setting_row(ui, "Anti-Aliasing", |ui, ctrl_w| {
                        let modes = [
                            AntiAliasingMode::Off,
                            AntiAliasingMode::Smooth,
                            AntiAliasingMode::HighQuality,
                        ];
                        let segs = [
                            SegmentOption {
                                id: "ed-aa-off",
                                label: "Off",
                                icon: None,
                                tooltip: "Disable tessellation AA",
                            },
                            SegmentOption {
                                id: "ed-aa-smooth",
                                label: "Smooth",
                                icon: None,
                                tooltip: "Standard smooth AA",
                            },
                            SegmentOption {
                                id: "ed-aa-hq",
                                label: "High",
                                icon: None,
                                tooltip: "High-quality feathering",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == prefs.anti_aliasing)
                            .unwrap_or(1);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(i) = out.clicked_index {
                            prefs.anti_aliasing = modes[i];
                        }
                    });

                    let mut ui_sc = f32::from(prefs.ui_scale_pct);
                    labeled_scrubber(
                        ui,
                        &mut ui_sc,
                        &ScrubberSpec {
                            id_salt: "ed_ui_scale",
                            label: "UI Scale",
                            min: f32::from(UI_SCALE_PCT_MIN),
                            max: f32::from(UI_SCALE_PCT_MAX),
                            default_value: 100.0,
                            step: 5.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                    prefs.ui_scale_pct = ui_sc.round() as u16;

                    let mut font_sc = f32::from(prefs.font_scale_pct);
                    labeled_scrubber(
                        ui,
                        &mut font_sc,
                        &ScrubberSpec {
                            id_salt: "ed_font_scale",
                            label: "Font Scale",
                            min: f32::from(FONT_SCALE_PCT_MIN),
                            max: f32::from(FONT_SCALE_PCT_MAX),
                            default_value: 100.0,
                            step: 5.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                    prefs.font_scale_pct = font_sc.round() as u16;

                    setting_toggle_row(ui, "SVG Crisp Icons", &mut prefs.use_svg_icons, "");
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
                    if setting_companion_app_row(
                        ui,
                        "editor_app_viewer",
                        "Image Viewer",
                        "Viewer Command",
                        "feh or command",
                        &mut vw_idx,
                        &mut config.apps.viewer.custom_command,
                    ) {
                        browse_companion_role = Some(EditorCompanionRole::Viewer);
                    }
                    config.apps.viewer.mode = CompanionAppMode::from_index(vw_idx);

                    let mut mgr_idx = config.apps.manager.mode.as_index();
                    if setting_companion_app_row(
                        ui,
                        "editor_app_manager",
                        "File / Image Manager",
                        "Manager Command",
                        "dolphin --select {path}",
                        &mut mgr_idx,
                        &mut config.apps.manager.custom_command,
                    ) {
                        browse_companion_role = Some(EditorCompanionRole::Manager);
                    }
                    config.apps.manager.mode = CompanionAppMode::from_index(mgr_idx);
                }
                2 => {
                    section_heading(ui, "Quick Actions (Pin Priority & Order)");
                    ui.add_space(6.0);
                    let all_items: Vec<OrganizerItem<'_>> = EditorQuickActionId::ALL
                        .iter()
                        .map(|&id| OrganizerItem {
                            id: id.short_label(),
                            label: id.short_label(),
                            icon: Some(quick_action_icon(id)),
                            repeatable: id == EditorQuickActionId::Separator,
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
                        240.0,
                    ) {
                        config.quick_actions.active = active_indices
                            .into_iter()
                            .filter_map(|i| EditorQuickActionId::ALL.get(i).copied())
                            .collect();
                        config.quick_actions.pinned = pinned_indices
                            .into_iter()
                            .filter_map(|i| EditorQuickActionId::ALL.get(i).copied())
                            .collect();
                        config.quick_actions = config.quick_actions.clone().sanitized();
                    }
                }
                _ => {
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
            }
        },
    );

    if open_canvas_bg_picker {
        custom_picker_open = true;
        open_canvas_bg_picker = false;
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
        for (i, r) in dlg_resp.tab_rects.iter().enumerate() {
            if let Some((tid, tlbl)) = SETTINGS_TABS.get(i) {
                push_semantic(
                    semantics,
                    format!("settings-tab-{tid}"),
                    "tab",
                    *tlbl,
                    *r,
                    i == tab_idx,
                );
            }
        }
        for &(act, rect) in &dlg_resp.footer_button_rects {
            let (id, label, enabled) = match act {
                DialogAction::RestoreDefault => {
                    ("settings-btn-restore-default", "Restore Default", true)
                }
                DialogAction::Ok => ("settings-btn-ok", "OK", true),
                DialogAction::Cancel => ("settings-btn-cancel", "Cancel", true),
                DialogAction::Apply => ("settings-btn-apply", "Apply", is_dirty_after),
                DialogAction::Extra(_) => continue,
            };
            semantics.push(ViewportSemanticNode {
                id: id.to_owned(),
                role: "button".to_owned(),
                label: label.to_owned(),
                rect: Some(rect),
                enabled,
                selected: false,
                visible: true,
                value: None,
            });
        }
        semantics.push(ViewportSemanticNode {
            id: "settings-dialog".to_owned(),
            role: "dialog".to_owned(),
            label: "Editor Settings".to_owned(),
            rect: Some(ctx.content_rect()),
            enabled: true,
            selected: false,
            visible: true,
            value: Some(
                SETTINGS_TABS[tab_idx.min(SETTINGS_TABS.len() - 1)]
                    .0
                    .to_owned(),
            ),
        });
    }

    EditorSettingsOutcome {
        config_changed,
        open_canvas_bg_picker,
        browse_companion_role,
    }
}
