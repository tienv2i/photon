//! App-local compact modal Settings dialog for `photon-image-manager` built directly on
//! [`comp_egui_kit::settings_dialog`], [`comp_egui_kit::segmented_control_sized`],
//! [`comp_egui_kit::dual_list_organizer`], and clean two-column right-aligned grid rows.

use comp_egui_kit::{
    AntiAliasingMode, DesignTokens, DialogAction, DialogFooterSpec, FONT_SCALE_PCT_MAX,
    FONT_SCALE_PCT_MIN, FontChoice, Icon, OrganizerItem, ScrubberSpec, SegmentOption, ThemeMode,
    UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN, active_palette, dual_list_organizer, labeled_scrubber,
    section_heading, segmented_control_sized, setting_companion_app_row, setting_dimensions_row,
    setting_row, setting_toggle_row, settings_dialog, sized_button,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{ComboBox, Context, Id, TextEdit};
use fw_protocol::CompanionAppMode;
use manager_protocol::{
    IoModeSetting, ManagerConfig, ManagerQuickActionId, ManagerSortField, ManagerSortOrder,
    ManagerThumbSize, ManagerViewMode, StartupFolderMode,
};

use crate::ui_prefs::ManagerUiPrefs;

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

const SETTINGS_TABS: [(&str, &str); 4] = [
    ("appearance", "Appearance"),
    ("manager", "Manager & Window"),
    ("quick_actions", "Quick Actions"),
    ("cache", "Cache & I/O"),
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
        ctx.data_mut(|d| {
            d.remove::<ManagerSettingsDraft>(draft_id);
        });
        return ManagerSettingsOutcome {
            config_changed: false,
            io_mode_changed: false,
            browse_custom_folder_requested: false,
            browse_companion_role: None,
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
    let pal = active_palette(ctx);
    let is_dirty = manager_draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    let footer_spec = DialogFooterSpec::restore_ok_cancel_apply(is_dirty);

    let dlg_resp = settings_dialog(
        ctx,
        "Manager Settings",
        490.0,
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
                                id: "theme-dark",
                                label: "Dark",
                                icon: None,
                                tooltip: "Dark studio theme",
                            },
                            SegmentOption {
                                id: "theme-light",
                                label: "Light",
                                icon: None,
                                tooltip: "Light studio theme",
                            },
                            SegmentOption {
                                id: "theme-system",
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
                        if let Some(idx) = out.clicked_index {
                            prefs.theme_mode = modes[idx];
                        }
                    });
                    setting_row(ui, "Display Font", |ui, ctrl_w| {
                        ComboBox::from_id_salt("manager_font_choice")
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
                    setting_row(ui, "Anti-Aliasing", |ui, ctrl_w| {
                        let segs = [
                            SegmentOption {
                                id: "aa-off",
                                label: "Off",
                                icon: None,
                                tooltip: "Crisp pixels without feathering",
                            },
                            SegmentOption {
                                id: "aa-smooth",
                                label: "Smooth",
                                icon: None,
                                tooltip: "Sub-pixel edge feathering",
                            },
                            SegmentOption {
                                id: "aa-msaa",
                                label: "4x MSAA",
                                icon: None,
                                tooltip: "Hardware 4x multisampling (restart)",
                            },
                        ];
                        let sel = AntiAliasingMode::ALL
                            .iter()
                            .position(|&a| a == prefs.anti_aliasing)
                            .unwrap_or(1);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            prefs.anti_aliasing = AntiAliasingMode::ALL[idx];
                        }
                    });

                    ui.add_space(6.0);
                    let mut ui_scale = f32::from(prefs.ui_scale_pct);
                    labeled_scrubber(
                        ui,
                        &mut ui_scale,
                        &ScrubberSpec {
                            id_salt: "manager_ui_scale",
                            label: "UI Scale",
                            min: f32::from(UI_SCALE_PCT_MIN),
                            max: f32::from(UI_SCALE_PCT_MAX),
                            default_value: 100.0,
                            step: 5.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                    prefs.ui_scale_pct = ui_scale.round() as u16;

                    ui.add_space(4.0);
                    let mut font_scale = f32::from(prefs.font_scale_pct);
                    labeled_scrubber(
                        ui,
                        &mut font_scale,
                        &ScrubberSpec {
                            id_salt: "manager_font_scale",
                            label: "Font Scale",
                            min: f32::from(FONT_SCALE_PCT_MIN),
                            max: f32::from(FONT_SCALE_PCT_MAX),
                            default_value: 100.0,
                            step: 5.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                    prefs.font_scale_pct = font_scale.round() as u16;

                    ui.add_space(8.0);
                    section_heading(ui, "Icons & Graphics");
                    ui.add_space(4.0);
                    setting_toggle_row(ui, "SVG Icons", &mut prefs.use_svg_icons, "Lucide vectors");
                    setting_toggle_row(
                        ui,
                        "GPU Acceleration",
                        &mut prefs.hardware_acceleration,
                        "Hardware Glow",
                    );
                    ui.label(
                        egui::RichText::new(
                            "Hardware Acceleration and 4x MSAA changes apply after restart.",
                        )
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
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
                        setting_row(ui, "Custom Folder", |ui, ctrl_w| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let btn_w = 68.0_f32;
                                let edit_w = (ctrl_w - btn_w - 6.0).max(80.0);
                                let mut path_buf = config
                                    .manager
                                    .custom_startup_folder
                                    .clone()
                                    .unwrap_or_default();
                                let resp = ui.add(
                                    TextEdit::singleline(&mut path_buf)
                                        .hint_text("/path/to/folder")
                                        .desired_width(edit_w),
                                );
                                if resp.changed() {
                                    let trimmed = path_buf.trim().to_owned();
                                    config.manager.custom_startup_folder = if trimmed.is_empty() {
                                        None
                                    } else {
                                        Some(trimmed)
                                    };
                                }
                                if sized_button(
                                    ui,
                                    "Browse…",
                                    None,
                                    comp_egui_kit::ButtonVariant::Secondary,
                                    true,
                                    DesignTokens::CONTROL_HEIGHT,
                                    8.0,
                                )
                                .clicked()
                                {
                                    browse_custom_folder_requested = true;
                                }
                            });
                        });
                    }

                    let mut min_w = u32::from(config.manager.min_width_pt);
                    let mut min_h = u32::from(config.manager.min_height_pt);
                    if setting_dimensions_row(
                        ui,
                        "Min Window Size",
                        &mut min_w,
                        480..=1920,
                        &mut min_h,
                        360..=1440,
                        " pt",
                    ) {
                        config.manager.min_width_pt = min_w as u16;
                        config.manager.min_height_pt = min_h as u16;
                    }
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
                    if setting_companion_app_row(
                        ui,
                        "manager_app_viewer",
                        "Image Viewer",
                        "Viewer Command",
                        "feh or command",
                        &mut vw_idx,
                        &mut config.apps.viewer.custom_command,
                    ) {
                        browse_companion_role = Some(ManagerCompanionRole::Viewer);
                    }
                    config.apps.viewer.mode = CompanionAppMode::from_index(vw_idx);

                    let mut ed_idx = config.apps.editor.mode.as_index();
                    if setting_companion_app_row(
                        ui,
                        "manager_app_editor",
                        "Image Editor",
                        "Editor Command",
                        "/usr/bin/gimp or command",
                        &mut ed_idx,
                        &mut config.apps.editor.custom_command,
                    ) {
                        browse_companion_role = Some(ManagerCompanionRole::Editor);
                    }
                    config.apps.editor.mode = CompanionAppMode::from_index(ed_idx);

                    let mut mgr_idx = config.apps.manager.mode.as_index();
                    if setting_companion_app_row(
                        ui,
                        "manager_app_manager",
                        "File Manager",
                        "Manager Command",
                        "dolphin --select {path}",
                        &mut mgr_idx,
                        &mut config.apps.manager.custom_command,
                    ) {
                        browse_companion_role = Some(ManagerCompanionRole::Manager);
                    }
                    config.apps.manager.mode = CompanionAppMode::from_index(mgr_idx);
                }
                2 => {
                    section_heading(ui, "Customize Quick Actions");
                    ui.add_space(6.0);
                    let all_items: Vec<OrganizerItem<'_>> = ManagerQuickActionId::ALL
                        .iter()
                        .map(|&id| OrganizerItem {
                            id: match id {
                                ManagerQuickActionId::Separator => "qa-separator",
                                ManagerQuickActionId::OpenFolder => "qa-open-folder",
                                ManagerQuickActionId::Copy => "qa-copy",
                                ManagerQuickActionId::Paste => "qa-paste",
                                ManagerQuickActionId::Rename => "qa-rename",
                                ManagerQuickActionId::Trash => "qa-trash",
                                ManagerQuickActionId::Refresh => "qa-refresh",
                            },
                            label: id.short_label(),
                            icon: Some(manager_quick_icon(id)),
                            repeatable: id == ManagerQuickActionId::Separator,
                        })
                        .collect();
                    let mut active_indices: Vec<usize> = config
                        .quick_actions
                        .active
                        .iter()
                        .filter_map(|id| ManagerQuickActionId::ALL.iter().position(|c| c == id))
                        .collect();
                    if dual_list_organizer(
                        ui,
                        "manager_quick_actions_org",
                        "All Quick Actions",
                        "Active Toolbar",
                        &all_items,
                        &mut active_indices,
                        252.0,
                    ) {
                        config.quick_actions.active = active_indices
                            .into_iter()
                            .filter_map(|i| ManagerQuickActionId::ALL.get(i).copied())
                            .collect();
                    }
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "Appearance & Settings remains pinned on the right end of the bar.",
                        )
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                }
                _ => {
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
        for (idx, rect) in dlg_resp.tab_rects.iter().enumerate() {
            if let Some((_, label)) = SETTINGS_TABS.get(idx) {
                semantics.push(ViewportSemanticNode {
                    id: format!("settings-tab-{idx}"),
                    role: "tab".to_owned(),
                    label: (*label).to_owned(),
                    rect: Some(*rect),
                    enabled: true,
                    selected: idx == prefs.settings_tab,
                    visible: true,
                    value: None,
                });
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
        let mut s_rect = ctx.content_rect();
        let win_id = egui::Id::unique(("photon_custom_modal_win", "Manager Settings"));
        if let Some(layer_r) = ctx.memory(|m| m.area_rect(win_id)) {
            s_rect = layer_r;
        }
        semantics.push(ViewportSemanticNode {
            id: "settings-dialog".to_owned(),
            role: "dialog".to_owned(),
            label: "Manager Settings".to_owned(),
            rect: Some(s_rect),
            enabled: true,
            selected: false,
            visible: true,
            value: Some(
                SETTINGS_TABS[prefs.settings_tab.min(SETTINGS_TABS.len() - 1)]
                    .0
                    .to_owned(),
            ),
        });
    }

    ManagerSettingsOutcome {
        config_changed,
        io_mode_changed,
        browse_custom_folder_requested,
        browse_companion_role,
    }
}
