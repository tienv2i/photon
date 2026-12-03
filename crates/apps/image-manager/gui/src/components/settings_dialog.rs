//! App-local compact modal Settings dialog for `photon-image-manager` built directly on
//! [`comp_egui_kit::settings_dialog`], [`comp_egui_kit::segmented_control_sized`],
//! [`comp_egui_kit::dual_list_organizer`], and clean two-column right-aligned grid rows.

use std::sync::{Arc, Mutex};

use comp_egui_kit::{
    AppearanceSectionOptions, CompanionAppField, DEFAULT_SETTINGS_WIDTH, DesignTokens,
    DialogFooterSpec, FontChoice, Icon, InputActionSizing, MinWindowFields, OrganizerHeight,
    OrganizerItem, PluginAvailabilityBadge, PluginManagementEntry, PluginModelDownloadState,
    PluginModelUiItem, PluginParamField, PluginParamKind, PluginParamRule,
    PluginsTabControllerOutcome, ScrubberSpec, SegmentOption, active_palette,
    appearance_settings_section, collect_settings_semantic_items, companion_apps_section,
    dual_list_organizer_with_priority, labeled_scrubber, render_plugin_detail_modal_step,
    render_plugins_tab_step, section_heading, segmented_control_sized, setting_input_action_row,
    setting_row, setting_toggle_row, settings_dialog,
};
use comp_egui_viewport::SemanticCollector;
use egui::{ComboBox, Context, Id};
use fw_protocol::CompanionAppMode;
use fw_protocol::plugin::{
    CAP_FILE_PATH, CAP_INSPECTOR_KV, CAP_OPEN_OUTPUT, CAP_PROGRESS_CANCEL, CAP_SELECTION_PATHS,
    CAP_UI_CONTEXT_MENU, CAP_UI_OPTIONS_MENU, CAP_UI_QUICK_ACTION, CAP_UI_SIDEBAR_PANEL,
    PluginTargetApp,
};
use fw_shell::plugin::{ModelDownloadProgress, PluginSettingsHost};
use manager_protocol::{
    IoModeSetting, ManagerConfig, ManagerQuickActionId, ManagerSortField, ManagerSortOrder,
    ManagerThumbSize, ManagerViewMode, StartupFolderMode, StartupWindowMode,
};

use crate::ui_prefs::ManagerUiPrefs;

fn manager_plugins_host(ctx: &Context) -> Arc<Mutex<PluginSettingsHost>> {
    let host_id = Id::unique("manager_plugins_settings_host");
    if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<PluginSettingsHost>>>(host_id)) {
        return existing;
    }
    let caps = vec![
        CAP_FILE_PATH.to_owned(),
        CAP_SELECTION_PATHS.to_owned(),
        CAP_PROGRESS_CANCEL.to_owned(),
        CAP_OPEN_OUTPUT.to_owned(),
        CAP_INSPECTOR_KV.to_owned(),
        CAP_UI_SIDEBAR_PANEL.to_owned(),
        CAP_UI_QUICK_ACTION.to_owned(),
        CAP_UI_CONTEXT_MENU.to_owned(),
        CAP_UI_OPTIONS_MENU.to_owned(),
    ];
    let profile = fw_storage::Profile::resolve(None, None, "PHOTON_MANAGER")
        .ok()
        .and_then(|p| matches!(p, fw_storage::Profile::Dev).then_some("dev"));
    let host = Arc::new(Mutex::new(PluginSettingsHost::new_for_app(
        profile,
        Some(PluginTargetApp::Manager),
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
    let host_arc = manager_plugins_host(ctx);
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

/// Apply a `.ttf`/`.otf` font file picked via OS file chooser into the open Manager Settings draft.
pub fn apply_picked_custom_font_to_draft(ctx: &Context, path: String) {
    let draft_id = manager_draft_id();
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<ManagerSettingsDraft>(draft_id) {
            draft.prefs.font_choice = FontChoice::CustomFile;
            draft.prefs.custom_font_path = path;
            d.insert_temp(draft_id, draft);
        }
    });
}

#[derive(Clone)]
struct ManagerSettingsDraft {
    prefs: ManagerUiPrefs,
    config: ManagerConfig,
}

fn manager_draft_id() -> Id {
    Id::unique("manager_settings_draft_state")
}

/// Apply a folder chosen via the OS folder picker into the open Settings draft without saving directly.
pub fn apply_picked_startup_folder_to_draft(ctx: &Context, folder: String) {
    let draft_id = manager_draft_id();
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<ManagerSettingsDraft>(draft_id) {
            draft.config.manager.custom_startup_folder = Some(folder);
            draft.config.manager.startup_folder_mode = StartupFolderMode::CustomFolder;
            d.insert_temp(draft_id, draft);
        }
    });
}

fn normalized_manager_cfg(prefs: &ManagerUiPrefs, cfg: &ManagerConfig) -> ManagerConfig {
    let mut out = cfg.clone();
    prefs.sync_to_config(&mut out);
    out.sanitized()
}

fn manager_draft_differs_from_live(
    draft: &ManagerSettingsDraft,
    live_prefs: &ManagerUiPrefs,
    live_cfg: &ManagerConfig,
) -> bool {
    let appearance_diff = draft.prefs.theme_mode != live_prefs.theme_mode
        || draft.prefs.ui_scale_pct != live_prefs.ui_scale_pct
        || draft.prefs.font_scale_pct != live_prefs.font_scale_pct
        || draft.prefs.font_choice != live_prefs.font_choice
        || draft.prefs.custom_font_path != live_prefs.custom_font_path
        || draft.prefs.use_svg_icons != live_prefs.use_svg_icons
        || draft.prefs.hardware_acceleration != live_prefs.hardware_acceleration
        || draft.prefs.anti_aliasing != live_prefs.anti_aliasing;
    appearance_diff
        || normalized_manager_cfg(&draft.prefs, &draft.config)
            != normalized_manager_cfg(live_prefs, live_cfg)
}

fn commit_manager_draft(
    prefs: &mut ManagerUiPrefs,
    config: &mut ManagerConfig,
    draft: &ManagerSettingsDraft,
) {
    prefs.theme_mode = draft.prefs.theme_mode;
    prefs.ui_scale_pct = draft.prefs.ui_scale_pct;
    prefs.font_scale_pct = draft.prefs.font_scale_pct;
    prefs.font_choice = draft.prefs.font_choice;
    prefs.custom_font_path = draft.prefs.custom_font_path.clone();
    prefs.use_svg_icons = draft.prefs.use_svg_icons;
    prefs.hardware_acceleration = draft.prefs.hardware_acceleration;
    prefs.anti_aliasing = draft.prefs.anti_aliasing;
    *config = normalized_manager_cfg(&draft.prefs, &draft.config);
}

const SETTINGS_TABS: [(&str, &str); 5] = [
    ("appearance", "Appearance"),
    ("manager", "Manager & Window"),
    ("quick_actions", "Quick Actions"),
    ("cache", "Cache & I/O"),
    ("plugins", "Plugins"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagerCompanionRole {
    Viewer,
    Editor,
    Manager,
}

/// Apply an executable chosen via the OS file picker into the open Manager Settings draft.
pub fn apply_picked_companion_command_to_draft(
    ctx: &Context,
    role: ManagerCompanionRole,
    command: String,
) {
    let draft_id = manager_draft_id();
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<ManagerSettingsDraft>(draft_id) {
            let slot = match role {
                ManagerCompanionRole::Viewer => &mut draft.config.apps.viewer,
                ManagerCompanionRole::Editor => &mut draft.config.apps.editor,
                ManagerCompanionRole::Manager => &mut draft.config.apps.manager,
            };
            slot.mode = CompanionAppMode::Custom;
            slot.custom_command = Some(command);
            d.insert_temp(draft_id, draft);
        }
    });
}

pub struct ManagerSettingsOutcome {
    pub config_changed: bool,
    pub io_mode_changed: bool,
    pub browse_custom_folder_requested: bool,
    pub browse_companion_role: Option<ManagerCompanionRole>,
    pub browse_custom_font: bool,
    pub browse_install_plugin: bool,
}

fn thumb_size_label(s: ManagerThumbSize) -> &'static str {
    match s {
        ManagerThumbSize::Xs => "XS",
        ManagerThumbSize::S => "S",
        ManagerThumbSize::M => "M",
        ManagerThumbSize::L => "L",
        ManagerThumbSize::Xl => "XL",
    }
}

fn sort_field_label(f: ManagerSortField) -> &'static str {
    match f {
        ManagerSortField::Name => "Name",
        ManagerSortField::Modified => "Modified",
        ManagerSortField::Size => "Size",
        ManagerSortField::Kind => "Type",
    }
}

fn io_mode_label(m: IoModeSetting) -> &'static str {
    match m {
        IoModeSetting::Auto => "Auto",
        IoModeSetting::Fast => "Fast (SSD)",
        IoModeSetting::Conservative => "Conservative (HDD/FUSE)",
        IoModeSetting::Manual => "Manual",
    }
}

fn manager_quick_icon(id: ManagerQuickActionId) -> Icon {
    match id {
        ManagerQuickActionId::Separator => Icon::Separator,
        ManagerQuickActionId::Spring => Icon::Move,
        ManagerQuickActionId::OpenFolder => Icon::FolderOpen,
        ManagerQuickActionId::Copy => Icon::Copy,
        ManagerQuickActionId::Paste => Icon::Paste,
        ManagerQuickActionId::Rename => Icon::Rename,
        ManagerQuickActionId::Trash => Icon::Trash,
        ManagerQuickActionId::Refresh => Icon::Refresh,
    }
}

pub fn render_manager_settings_dialog(
    ctx: &Context,
    prefs: &mut ManagerUiPrefs,
    config: &mut ManagerConfig,
    semantics: &mut SemanticCollector,
) -> ManagerSettingsOutcome {
    let draft_id = manager_draft_id();
    if !prefs.show_settings_dialog {
        let mut noop = PluginsTabControllerOutcome::default();
        render_plugin_detail_modal_step(ctx, false, &[], &mut noop);
        ctx.data_mut(|d| {
            d.remove::<ManagerSettingsDraft>(draft_id);
        });
        return ManagerSettingsOutcome {
            config_changed: false,
            io_mode_changed: false,
            browse_custom_folder_requested: false,
            browse_companion_role: None,
            browse_custom_font: false,
            browse_install_plugin: false,
        };
    }

    let before_prefs = prefs.clone();
    let before_cfg = config.clone();
    let mut draft = ctx
        .data(|d| d.get_temp::<ManagerSettingsDraft>(draft_id))
        .unwrap_or_else(|| ManagerSettingsDraft {
            prefs: prefs.clone(),
            config: config.clone(),
        });

    let mut open = prefs.show_settings_dialog;
    let mut tab_idx = prefs.settings_tab;
    let mut browse_custom_folder_requested = false;
    let mut browse_companion_role: Option<ManagerCompanionRole> = None;
    let mut browse_custom_font = false;
    let mut plugins_out = PluginsTabControllerOutcome::default();
    let (plugin_entries, plugin_rejected, plugin_notice, plugins_active) = {
        let host_arc = manager_plugins_host(ctx);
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
    let is_dirty = manager_draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    let footer_spec = DialogFooterSpec::restore_ok_cancel_apply(is_dirty);

    let dlg_resp = settings_dialog(
        ctx,
        "Manager Settings",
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
                    let mut common = prefs.common_prefs();
                    let app_out = appearance_settings_section(
                        ui,
                        &mut common,
                        &AppearanceSectionOptions {
                            show_gpu_acceleration: true,
                            min_window_spec: Some(MinWindowFields {
                                label: "Min Window Size",
                                width_pt: u32::from(config.manager.min_width_pt),
                                width_range: 480..=1920,
                                height_pt: u32::from(config.manager.min_height_pt),
                                height_range: 360..=1440,
                            }),
                            ..Default::default()
                        },
                    );
                    prefs.apply_common_prefs(&common);
                    if app_out.browse_custom_font {
                        browse_custom_font = true;
                    }
                    if let Some([mw, mh]) = app_out.min_window_size_pt {
                        config.manager.min_width_pt = mw as u16;
                        config.manager.min_height_pt = mh as u16;
                    }
                }
                1 => {
                    section_heading(ui, "Default View, Sorting & Window");
                    ui.add_space(6.0);
                    setting_row(ui, "Default View Mode", |ui, ctrl_w| {
                        let modes = [
                            ManagerViewMode::Grid,
                            ManagerViewMode::List,
                            ManagerViewMode::Details,
                        ];
                        let segs = [
                            SegmentOption {
                                id: "view-grid",
                                label: "Grid",
                                icon: None,
                                tooltip: "Thumbnail grid cards",
                            },
                            SegmentOption {
                                id: "view-list",
                                label: "List",
                                icon: None,
                                tooltip: "Compact single-line rows",
                            },
                            SegmentOption {
                                id: "view-details",
                                label: "Details",
                                icon: None,
                                tooltip: "Columns for Name, Type, Size, Modified",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == config.manager.default_view_mode)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            config.manager.default_view_mode = modes[idx];
                        }
                    });
                    setting_row(ui, "Thumbnail Size", |ui, ctrl_w| {
                        ComboBox::from_id_salt("manager_def_thumb_sz")
                            .selected_text(thumb_size_label(config.manager.default_thumb_size))
                            .width(ctrl_w)
                            .show_ui(ui, |ui| {
                                for sz in [
                                    ManagerThumbSize::Xs,
                                    ManagerThumbSize::S,
                                    ManagerThumbSize::M,
                                    ManagerThumbSize::L,
                                    ManagerThumbSize::Xl,
                                ] {
                                    ui.selectable_value(
                                        &mut config.manager.default_thumb_size,
                                        sz,
                                        thumb_size_label(sz),
                                    );
                                }
                            });
                    });
                    setting_row(ui, "Default Sort Field", |ui, ctrl_w| {
                        ComboBox::from_id_salt("manager_def_sort_field")
                            .selected_text(sort_field_label(config.manager.default_sort_field))
                            .width(ctrl_w)
                            .show_ui(ui, |ui| {
                                for f in [
                                    ManagerSortField::Name,
                                    ManagerSortField::Modified,
                                    ManagerSortField::Size,
                                    ManagerSortField::Kind,
                                ] {
                                    ui.selectable_value(
                                        &mut config.manager.default_sort_field,
                                        f,
                                        sort_field_label(f),
                                    );
                                }
                            });
                    });
                    setting_row(ui, "Default Sort Order", |ui, ctrl_w| {
                        let orders = [ManagerSortOrder::Asc, ManagerSortOrder::Desc];
                        let segs = [
                            SegmentOption {
                                id: "ord-asc",
                                label: "Ascending",
                                icon: None,
                                tooltip: "Sort A -> Z / smallest first",
                            },
                            SegmentOption {
                                id: "ord-desc",
                                label: "Descending",
                                icon: None,
                                tooltip: "Sort Z -> A / largest first",
                            },
                        ];
                        let sel = orders
                            .iter()
                            .position(|&o| o == config.manager.default_sort_order)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            config.manager.default_sort_order = orders[idx];
                        }
                    });
                    setting_row(ui, "Startup Folder", |ui, ctrl_w| {
                        ComboBox::from_id_salt("manager_startup_folder_mode")
                            .selected_text(config.manager.startup_folder_mode.label())
                            .width(ctrl_w)
                            .show_ui(ui, |ui| {
                                for m in StartupFolderMode::ALL {
                                    ui.selectable_value(
                                        &mut config.manager.startup_folder_mode,
                                        m,
                                        m.label(),
                                    );
                                }
                            });
                    });
                    if config.manager.startup_folder_mode == StartupFolderMode::CustomFolder {
                        let mut path_buf = config
                            .manager
                            .custom_startup_folder
                            .clone()
                            .unwrap_or_default();
                        let row = setting_input_action_row(
                            ui,
                            "mgr_custom_folder",
                            "Custom Folder",
                            &mut path_buf,
                            "/path/to/folder",
                            InputActionSizing::Fluid,
                            "Browse…",
                            None,
                            true,
                        );
                        if row.input.changed() {
                            let trimmed = path_buf.trim().to_owned();
                            config.manager.custom_startup_folder = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed)
                            };
                        }
                        if row.action.clicked() {
                            browse_custom_folder_requested = true;
                        }
                    }

                    setting_row(ui, "Startup Sizing", |ui, ctrl_w| {
                        let modes = [StartupWindowMode::LastState, StartupWindowMode::Maximize];
                        let segs = [
                            SegmentOption {
                                id: "mgr-fit-last",
                                label: "Last State",
                                icon: None,
                                tooltip: "Restore last window size and maximized state",
                            },
                            SegmentOption {
                                id: "mgr-fit-max",
                                label: "Maximize",
                                icon: None,
                                tooltip: "Always open window maximized",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == config.manager.startup_sizing)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            config.manager.startup_sizing = modes[idx];
                        }
                    });
                    setting_toggle_row(
                        ui,
                        "Session State",
                        &mut config.manager.remember_ui_state,
                        "Restore panels, tree & view",
                    );
                    setting_toggle_row(
                        ui,
                        "Hidden Files",
                        &mut config.manager.show_hidden,
                        "Show dot-files by default",
                    );

                    ui.add_space(10.0);
                    section_heading(ui, "Companion Applications");
                    ui.add_space(4.0);
                    let mut vw_idx = config.apps.viewer.mode.as_index();
                    let mut ed_idx = config.apps.editor.mode.as_index();
                    let mut mgr_idx = config.apps.manager.mode.as_index();
                    let clicked = companion_apps_section(
                        ui,
                        &mut [
                            CompanionAppField {
                                id_salt: "manager_app_viewer",
                                label: "Image Viewer",
                                custom_label: "Viewer Command",
                                hint: "feh or command",
                                mode_idx: &mut vw_idx,
                                custom_command: &mut config.apps.viewer.custom_command,
                            },
                            CompanionAppField {
                                id_salt: "manager_app_editor",
                                label: "Image Editor",
                                custom_label: "Editor Command",
                                hint: "/usr/bin/gimp or command",
                                mode_idx: &mut ed_idx,
                                custom_command: &mut config.apps.editor.custom_command,
                            },
                            CompanionAppField {
                                id_salt: "manager_app_manager",
                                label: "File Manager",
                                custom_label: "Manager Command",
                                hint: "dolphin --select {path}",
                                mode_idx: &mut mgr_idx,
                                custom_command: &mut config.apps.manager.custom_command,
                            },
                        ],
                    );
                    if clicked == Some(0) {
                        browse_companion_role = Some(ManagerCompanionRole::Viewer);
                    } else if clicked == Some(1) {
                        browse_companion_role = Some(ManagerCompanionRole::Editor);
                    } else if clicked == Some(2) {
                        browse_companion_role = Some(ManagerCompanionRole::Manager);
                    }
                    config.apps.viewer.mode = CompanionAppMode::from_index(vw_idx);
                    config.apps.editor.mode = CompanionAppMode::from_index(ed_idx);
                    config.apps.manager.mode = CompanionAppMode::from_index(mgr_idx);
                }
                2 => {
                    section_heading(ui, "Customize Quick Actions");
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Add Spring items to push trailing buttons right, and Pin priority actions to keep them visible when narrow.",
                        )
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                    ui.add_space(6.0);
                    let all_items: Vec<OrganizerItem<'_>> = ManagerQuickActionId::ALL
                        .iter()
                        .map(|&id| OrganizerItem {
                            id: match id {
                                ManagerQuickActionId::Separator => "qa-separator",
                                ManagerQuickActionId::Spring => "qa-spring",
                                ManagerQuickActionId::OpenFolder => "qa-open-folder",
                                ManagerQuickActionId::Copy => "qa-copy",
                                ManagerQuickActionId::Paste => "qa-paste",
                                ManagerQuickActionId::Rename => "qa-rename",
                                ManagerQuickActionId::Trash => "qa-trash",
                                ManagerQuickActionId::Refresh => "qa-refresh",
                            },
                            label: id.short_label(),
                            icon: Some(manager_quick_icon(id)),
                            repeatable: matches!(
                                id,
                                ManagerQuickActionId::Separator | ManagerQuickActionId::Spring
                            ),
                        })
                        .collect();
                    let mut active_indices: Vec<usize> = config
                        .quick_actions
                        .active
                        .iter()
                        .filter_map(|id| ManagerQuickActionId::ALL.iter().position(|c| c == id))
                        .collect();
                    let mut pinned_indices: Vec<usize> = config
                        .quick_actions
                        .pinned
                        .iter()
                        .filter_map(|id| ManagerQuickActionId::ALL.iter().position(|c| c == id))
                        .collect();
                    if dual_list_organizer_with_priority(
                        ui,
                        "manager_quick_actions_org",
                        "All Quick Actions",
                        "Active Toolbar",
                        &all_items,
                        &mut active_indices,
                        Some(&mut pinned_indices),
                        OrganizerHeight::Fill,
                    ) {
                        config.quick_actions.active = active_indices
                            .into_iter()
                            .filter_map(|i| ManagerQuickActionId::ALL.get(i).copied())
                            .collect();
                        config.quick_actions.pinned = pinned_indices
                            .into_iter()
                            .filter_map(|i| ManagerQuickActionId::ALL.get(i).copied())
                            .collect();
                    }
                }
                3 => {
                    section_heading(ui, "Thumbnail Cache & I/O");
                    ui.add_space(6.0);
                    setting_row(ui, "I/O Profile", |ui, ctrl_w| {
                        ComboBox::from_id_salt("manager_io_mode")
                            .selected_text(io_mode_label(config.cache.io_mode))
                            .width(ctrl_w)
                            .show_ui(ui, |ui| {
                                for m in [
                                    IoModeSetting::Auto,
                                    IoModeSetting::Fast,
                                    IoModeSetting::Conservative,
                                    IoModeSetting::Manual,
                                ] {
                                    ui.selectable_value(
                                        &mut config.cache.io_mode,
                                        m,
                                        io_mode_label(m),
                                    );
                                }
                            });
                    });

                    ui.add_space(4.0);
                    let mut ram_mib = config.cache.thumb_ram_budget_mib as f32;
                    labeled_scrubber(
                        ui,
                        &mut ram_mib,
                        &ScrubberSpec {
                            id_salt: "manager_ram_mib",
                            label: "Thumbnail RAM LRU",
                            min: 16.0,
                            max: 512.0,
                            default_value: 96.0,
                            step: 16.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.cache.thumb_ram_budget_mib = ram_mib.round().clamp(16.0, 512.0) as u32;

                    ui.add_space(4.0);
                    let mut gpu_mib = config.cache.thumb_gpu_budget_mib as f32;
                    labeled_scrubber(
                        ui,
                        &mut gpu_mib,
                        &ScrubberSpec {
                            id_salt: "manager_gpu_mib",
                            label: "Thumbnail GPU LRU",
                            min: 16.0,
                            max: 256.0,
                            default_value: 64.0,
                            step: 8.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.cache.thumb_gpu_budget_mib = gpu_mib.round().clamp(16.0, 256.0) as u32;

                    ui.add_space(4.0);
                    let mut disk_mib = config.cache.thumb_disk_budget_mib as f32;
                    labeled_scrubber(
                        ui,
                        &mut disk_mib,
                        &ScrubberSpec {
                            id_salt: "manager_disk_mib",
                            label: "Disk Cache Budget",
                            min: 64.0,
                            max: 2048.0,
                            default_value: 512.0,
                            step: 64.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.cache.thumb_disk_budget_mib =
                        disk_mib.round().clamp(64.0, 2048.0) as u32;

                    ui.add_space(4.0);
                    let mut threads = f32::from(config.cache.worker_threads);
                    labeled_scrubber(
                        ui,
                        &mut threads,
                        &ScrubberSpec {
                            id_salt: "manager_threads",
                            label: "Decode Workers",
                            min: 1.0,
                            max: 8.0,
                            default_value: 2.0,
                            step: 1.0,
                            decimals: 0,
                            suffix: "",
                        },
                    );
                    config.cache.worker_threads = threads.round().clamp(1.0, 8.0) as u8;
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

    prefs.settings_tab = tab_idx;

    if dlg_resp.restore_default_clicked {
        let favs = draft.config.manager.favorites.clone();
        let last = draft.config.manager.last_folder.clone();
        let defaults_prefs = ManagerUiPrefs {
            show_quick_access: draft.prefs.show_quick_access,
            show_explorer: draft.prefs.show_explorer,
            show_preview: draft.prefs.show_preview,
            show_info: draft.prefs.show_info,
            show_thumbnails: draft.prefs.show_thumbnails,
            explorer_show_root: draft.prefs.explorer_show_root,
            left_dock: draft.prefs.left_dock.clone(),
            right_dock: draft.prefs.right_dock.clone(),
            show_settings_dialog: true,
            settings_tab: tab_idx,
            ..Default::default()
        };
        let mut defaults_cfg = ManagerConfig::default();
        defaults_cfg.manager.favorites = favs;
        defaults_cfg.manager.last_folder = last;
        defaults_prefs.sync_to_config(&mut defaults_cfg);
        draft.prefs = defaults_prefs;
        draft.config = defaults_cfg;
    }

    let mut config_changed = false;
    let mut io_mode_changed = false;

    let mut is_dirty_after = manager_draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    if dlg_resp.restore_default_clicked || is_dirty_after != is_dirty {
        ctx.request_repaint();
    }

    if dlg_resp.apply_clicked || dlg_resp.ok_clicked {
        commit_manager_draft(prefs, config, &draft);
        io_mode_changed = config.cache.io_mode != before_cfg.cache.io_mode;
        config_changed = is_dirty_after;
        is_dirty_after = false;
        ctx.request_repaint();
    }

    if dlg_resp.cancel_clicked || !dlg_resp.is_open {
        prefs.show_settings_dialog = false;
        ctx.data_mut(|d| {
            d.remove::<ManagerSettingsDraft>(draft_id);
        });
    } else {
        prefs.show_settings_dialog = true;
        ctx.data_mut(|d| {
            d.insert_temp(draft_id, draft);
        });
    }

    if prefs.show_settings_dialog {
        let tab_labels: Vec<&str> = SETTINGS_TABS.iter().map(|(_, label)| *label).collect();
        for item in collect_settings_semantic_items(
            "Manager Settings",
            &dlg_resp,
            ctx.content_rect(),
            &tab_labels,
            prefs.settings_tab,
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
        let host_arc = manager_plugins_host(ctx);
        let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        dispatch_plugins_outcome(ctx, &mut host, &plugins_out)
    };

    ManagerSettingsOutcome {
        config_changed,
        io_mode_changed,
        browse_custom_folder_requested,
        browse_companion_role,
        browse_custom_font,
        browse_install_plugin,
    }
}
