//! App-local compact modal Settings dialog built directly on [`comp_egui_kit::settings_dialog`],
//! [`comp_egui_kit::segmented_control_sized`], [`comp_egui_kit::preset_color_dropdown`],
//! [`comp_egui_kit::color_picker_dialog`], [`comp_egui_kit::dual_list_organizer`], and clean
//! two-column right-aligned grid rows.

use comp_egui_kit::{
    AntiAliasingMode, ColorPresetOption, DesignTokens, DialogAction, DialogFooterSpec,
    FONT_SCALE_PCT_MAX, FONT_SCALE_PCT_MIN, FontChoice, Icon, OrganizerHeight, OrganizerItem,
    ScrubberSpec, SegmentOption, ThemeMode, UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN, active_palette,
    color_picker_dialog, dual_list_organizer_with_priority, labeled_scrubber,
    preset_color_dropdown, section_heading, segmented_control_sized, setting_companion_app_row,
    setting_dimensions_row, setting_row, setting_toggle_row, settings_dialog,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{ComboBox, Context, Id};
use fw_protocol::CompanionAppMode;
use viewer_protocol::{
    IoModeSetting, StartupOpenMode, StartupWindowFitMode, ToolbarIconSize, ViewerConfig,
    ViewerQuickActionId, ViewportBackground, WindowInstanceMode,
};

use crate::ui_prefs::ViewerUiPrefs;

#[derive(Clone)]
struct ViewerSettingsDraft {
    prefs: ViewerUiPrefs,
    config: ViewerConfig,
}

fn normalized_viewer_cfg(prefs: &ViewerUiPrefs, cfg: &ViewerConfig) -> ViewerConfig {
    let mut out = cfg.clone();
    out.filmstrip.tile_height_pt = prefs.tile_height_pt.clamp(64, 180);
    out.appearance.toolbar_icon_size = prefs.toolbar_icon_size;
    out.sanitized()
}

fn draft_differs_from_live(
    draft: &ViewerSettingsDraft,
    live_prefs: &ViewerUiPrefs,
    live_cfg: &ViewerConfig,
) -> bool {
    let appearance_changed = draft.prefs.theme_mode != live_prefs.theme_mode
        || draft.prefs.ui_scale_pct != live_prefs.ui_scale_pct
        || draft.prefs.font_scale_pct != live_prefs.font_scale_pct
        || draft.prefs.font_choice != live_prefs.font_choice
        || draft.prefs.custom_font_path != live_prefs.custom_font_path
        || draft.prefs.tile_height_pt != live_prefs.tile_height_pt
        || draft.prefs.viewport_bg != live_prefs.viewport_bg
        || draft.prefs.viewport_custom_rgb != live_prefs.viewport_custom_rgb
        || draft.prefs.use_svg_icons != live_prefs.use_svg_icons
        || draft.prefs.hardware_acceleration != live_prefs.hardware_acceleration
        || draft.prefs.anti_aliasing != live_prefs.anti_aliasing;
    appearance_changed
        || normalized_viewer_cfg(&draft.prefs, &draft.config)
            != normalized_viewer_cfg(live_prefs, live_cfg)
}

fn commit_viewer_draft(
    prefs: &mut ViewerUiPrefs,
    config: &mut ViewerConfig,
    draft: &ViewerSettingsDraft,
) {
    prefs.theme_mode = draft.prefs.theme_mode;
    prefs.ui_scale_pct = draft.prefs.ui_scale_pct;
    prefs.font_scale_pct = draft.prefs.font_scale_pct;
    prefs.font_choice = draft.prefs.font_choice;
    prefs.custom_font_path = draft.prefs.custom_font_path.clone();
    prefs.viewport_bg = draft.prefs.viewport_bg;
    prefs.viewport_custom_rgb = draft.prefs.viewport_custom_rgb;
    prefs.use_svg_icons = draft.prefs.use_svg_icons;
    prefs.toolbar_icon_size = draft.prefs.toolbar_icon_size;
    prefs.hardware_acceleration = draft.prefs.hardware_acceleration;
    prefs.anti_aliasing = draft.prefs.anti_aliasing;
    prefs.tile_height_pt = draft.prefs.tile_height_pt.clamp(64, 180);
    *config = normalized_viewer_cfg(&draft.prefs, &draft.config);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerCompanionRole {
    Editor,
    Manager,
}

/// Apply an executable chosen via the OS file picker into the open Viewer Settings draft.
pub fn apply_picked_companion_command_to_draft(
    ctx: &Context,
    role: ViewerCompanionRole,
    command: String,
) {
    let draft_id = Id::unique("viewer_settings_draft_state");
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<ViewerSettingsDraft>(draft_id) {
            let slot = match role {
                ViewerCompanionRole::Editor => &mut draft.config.apps.editor,
                ViewerCompanionRole::Manager => &mut draft.config.apps.manager,
            };
            slot.mode = CompanionAppMode::Custom;
            slot.custom_command = Some(command);
            d.insert_temp(draft_id, draft);
        }
    });
}

pub struct SettingsRenderOutcome {
    pub config_changed: bool,
    pub io_mode_changed: bool,
    pub browse_companion_role: Option<ViewerCompanionRole>,
}

const SETTINGS_TABS: [(&str, &str); 4] = [
    ("appearance", "Appearance"),
    ("window", "Window & Startup"),
    ("quick_actions", "Quick Actions"),
    ("performance", "I/O & Cache"),
];

fn io_mode_label(mode: IoModeSetting) -> &'static str {
    match mode {
        IoModeSetting::Auto => "Auto (Volume-Aware)",
        IoModeSetting::Fast => "Fast (SSD / tmpfs)",
        IoModeSetting::Conservative => "Conservative (HDD / FUSE)",
        IoModeSetting::Manual => "Manual",
    }
}

fn viewer_quick_icon(id: ViewerQuickActionId) -> Icon {
    match id {
        ViewerQuickActionId::Separator => Icon::Separator,
        ViewerQuickActionId::Spring => Icon::Move,
        ViewerQuickActionId::ViewModeGroup => Icon::ViewGrid,
        ViewerQuickActionId::OpenFile => Icon::OpenFile,
        ViewerQuickActionId::OpenFolder => Icon::FolderOpen,
        ViewerQuickActionId::Refresh => Icon::Refresh,
        ViewerQuickActionId::ZoomGroup | ViewerQuickActionId::ZoomIn => Icon::ZoomIn,
        ViewerQuickActionId::ZoomOut => Icon::ZoomOut,
        ViewerQuickActionId::ActualSize => Icon::ActualSize,
        ViewerQuickActionId::FitWindow => Icon::FitView,
        ViewerQuickActionId::ActionGroup => Icon::RotateRight,
        ViewerQuickActionId::FlipH => Icon::FlipHorizontal,
        ViewerQuickActionId::FlipV => Icon::FlipVertical,
        ViewerQuickActionId::NavGroup | ViewerQuickActionId::Fullscreen => Icon::Fullscreen,
        ViewerQuickActionId::Prev => Icon::ChevronLeft,
        ViewerQuickActionId::Next => Icon::ChevronRight,
        ViewerQuickActionId::RotateLeft => Icon::RotateLeft,
        ViewerQuickActionId::RotateRight => Icon::RotateRight,
        ViewerQuickActionId::ResetRotate => Icon::ResetRotate,
        ViewerQuickActionId::ViewSingle => Icon::ViewSingle,
        ViewerQuickActionId::ViewDual => Icon::ViewDual,
        ViewerQuickActionId::ViewManhwa => Icon::ViewManhwa,
        ViewerQuickActionId::ReaderOptions => Icon::Sliders,
        ViewerQuickActionId::Filmstrip => Icon::Filmstrip,
        ViewerQuickActionId::ColorAdjust => Icon::ColorTune,
        ViewerQuickActionId::Info => Icon::Info,
        ViewerQuickActionId::Inspector => Icon::Search,
        ViewerQuickActionId::Edit => Icon::Edit,
        ViewerQuickActionId::QuickEdit => Icon::Crop,
        ViewerQuickActionId::Print => Icon::Print,
        ViewerQuickActionId::BackToManager => Icon::ArrowLeft,
    }
}

/// Render the centered blocking Settings modal dialog + child HSV Color Picker modal if open.
/// Edits are staged into a draft state; changes only apply/persist on `Apply` or `OK`,
/// while `Cancel`/`Esc`/`×` discard uncommitted edits and `Restore Default` resets the draft.
pub fn render_settings_dialog(
    ctx: &Context,
    prefs: &mut ViewerUiPrefs,
    config: &mut ViewerConfig,
    semantics: &mut SemanticCollector,
) -> SettingsRenderOutcome {
    let picker_open_id = Id::unique("viewer_bg_custom_picker_open");
    let draft_id = Id::unique("viewer_settings_draft_state");
    if !prefs.show_settings_dialog {
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, false);
            d.remove::<ViewerSettingsDraft>(draft_id);
        });
        return SettingsRenderOutcome {
            config_changed: false,
            io_mode_changed: false,
            browse_companion_role: None,
        };
    }

    let before_prefs = prefs.clone();
    let before_cfg = config.clone();
    let mut draft = ctx
        .data(|d| d.get_temp::<ViewerSettingsDraft>(draft_id))
        .unwrap_or_else(|| ViewerSettingsDraft {
            prefs: prefs.clone(),
            config: config.clone(),
        });

    let mut open = prefs.show_settings_dialog;
    let mut tab_idx = prefs.settings_tab;
    let mut browse_companion_role: Option<ViewerCompanionRole> = None;
    let pal = active_palette(ctx);
    let mut custom_picker_open = ctx
        .data(|d| d.get_temp::<bool>(picker_open_id))
        .unwrap_or(false);

    // If the child Color Picker modal is already open, let it handle Esc before Settings does.
    let mut handled_picker_before = false;
    if custom_picker_open {
        let pick_out = color_picker_dialog(
            ctx,
            "viewer_bg_color",
            &mut custom_picker_open,
            &mut draft.prefs.viewport_custom_rgb,
        );
        if pick_out.applied || pick_out.open {
            draft.prefs.viewport_bg = ViewportBackground::Custom;
        }
        handled_picker_before = true;
    }

    let is_dirty = draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    let footer_spec = DialogFooterSpec::restore_ok_cancel_apply(is_dirty);

    let dlg_resp = settings_dialog(
        ctx,
        "Settings",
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
                        ComboBox::from_id_salt("viewer_font_choice")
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
                    setting_row(ui, "Viewport Background", |ui, ctrl_w| {
                        let bg_opts: Vec<ColorPresetOption<'_>> = ViewportBackground::ALL
                            .iter()
                            .map(|&bg| ColorPresetOption {
                                label: bg.label(),
                                swatch_rgb: if bg == ViewportBackground::Custom {
                                    Some(prefs.viewport_custom_rgb)
                                } else {
                                    bg.resolve_rgb(prefs.viewport_custom_rgb)
                                },
                                is_checkerboard: bg.is_checkerboard(),
                                is_custom: bg == ViewportBackground::Custom,
                            })
                            .collect();
                        let sel_idx = ViewportBackground::ALL
                            .iter()
                            .position(|&b| b == prefs.viewport_bg)
                            .unwrap_or(0);
                        let dd_out = preset_color_dropdown(
                            ui,
                            "viewer_viewport_bg_dd",
                            &bg_opts,
                            sel_idx,
                            prefs.viewport_custom_rgb,
                            ctrl_w,
                        );
                        semantics.push(ViewportSemanticNode {
                            id: "settings-viewport-bg".to_owned(),
                            role: "combobox".to_owned(),
                            label: "Viewport Background".to_owned(),
                            rect: dd_out.button_rect,
                            enabled: true,
                            selected: false,
                            visible: true,
                            value: Some(prefs.viewport_bg.label().to_owned()),
                        });
                        if let Some(cust_r) = dd_out.custom_item_rect {
                            semantics.push(ViewportSemanticNode {
                                id: "settings-viewport-bg-custom".to_owned(),
                                role: "menuitem".to_owned(),
                                label: "Custom Color".to_owned(),
                                rect: Some(cust_r),
                                enabled: true,
                                selected: prefs.viewport_bg == ViewportBackground::Custom,
                                visible: true,
                                value: None,
                            });
                        }
                        if let Some(idx) = dd_out.selected_index
                            && let Some(&bg) = ViewportBackground::ALL.get(idx)
                        {
                            prefs.viewport_bg = bg;
                        }
                        if dd_out.open_custom_picker {
                            custom_picker_open = true;
                        }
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
                            id_salt: "viewer_ui_scale",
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
                            id_salt: "viewer_font_scale",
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
                    let mut points = prefs.toolbar_icon_size.button_side_pt();
                    let response = labeled_scrubber(
                        ui,
                        &mut points,
                        &ScrubberSpec {
                            id_salt: "viewer_toolbar_icon_size",
                            label: "Toolbar Icon Size",
                            min: f32::from(ToolbarIconSize::MIN_PT),
                            max: f32::from(ToolbarIconSize::MAX_PT),
                            default_value: f32::from(ToolbarIconSize::DEFAULT_PT),
                            step: 1.0,
                            decimals: 0,
                            suffix: " pt",
                        },
                    );
                    prefs.toolbar_icon_size = ToolbarIconSize::new(points.round() as u16);
                    semantics.push(ViewportSemanticNode {
                        id: "select-toolbar-icon-size".to_owned(),
                        role: "slider".to_owned(),
                        label: "Toolbar Icon Size".to_owned(),
                        rect: Some(response.rect),
                        enabled: response.enabled(),
                        selected: false,
                        visible: ui.is_rect_visible(response.rect),
                        value: Some(format!("{} pt", prefs.toolbar_icon_size.points())),
                    });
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
                    section_heading(ui, "Window & Startup");
                    ui.add_space(6.0);
                    setting_row(ui, "Open Image", |ui, ctrl_w| {
                        let modes = [StartupOpenMode::Immediate, StartupOpenMode::DecodeFirst];
                        let options = [
                            SegmentOption {
                                id: "startup-open-immediate",
                                label: "Immediate",
                                icon: None,
                                tooltip: "Show the new window while the first image loads",
                            },
                            SegmentOption {
                                id: "startup-open-decode-first",
                                label: "Decode First",
                                icon: None,
                                tooltip: "Decode the first image and size the new window before showing it",
                            },
                        ];
                        let selected =
                            usize::from(config.window.startup_open == StartupOpenMode::DecodeFirst);
                        let out = segmented_control_sized(
                            ui,
                            &options,
                            selected,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(index) = out.clicked_index {
                            config.window.startup_open = modes[index];
                        }
                        for (index, (option, rect)) in
                            options.iter().zip(&out.item_rects).enumerate()
                        {
                            semantics.push(ViewportSemanticNode {
                                id: option.id.to_owned(),
                                role: "button".to_owned(),
                                label: option.label.to_owned(),
                                rect: Some(*rect),
                                enabled: true,
                                selected: config.window.startup_open == modes[index],
                                visible: ui.is_rect_visible(*rect),
                                value: None,
                            });
                        }
                    });
                    setting_row(ui, "Startup Sizing", |ui, ctrl_w| {
                        let modes = [
                            StartupWindowFitMode::AutoFit,
                            StartupWindowFitMode::RememberLastSize,
                            StartupWindowFitMode::FixedSize,
                        ];
                        let segs = [
                            SegmentOption {
                                id: "fit-auto",
                                label: "AutoFit",
                                icon: None,
                                tooltip: "Smart fit to first opened image",
                            },
                            SegmentOption {
                                id: "fit-last",
                                label: "Last State",
                                icon: None,
                                tooltip: "Restore last window size and maximized state",
                            },
                            SegmentOption {
                                id: "fit-fixed",
                                label: "Fixed",
                                icon: None,
                                tooltip: "Open at fixed configured size",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == config.window.startup_fit)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            config.window.startup_fit = modes[idx];
                        }
                    });
                    setting_row(ui, "Window Policy", |ui, ctrl_w| {
                        let modes = [
                            WindowInstanceMode::MultiWindow,
                            WindowInstanceMode::SingleWindowReuse,
                        ];
                        let segs = [
                            SegmentOption {
                                id: "win-multi",
                                label: "Multi-Window",
                                icon: None,
                                tooltip: "Open each launch in a parallel window",
                            },
                            SegmentOption {
                                id: "win-reuse",
                                label: "Reuse Single",
                                icon: None,
                                tooltip: "Forward file opens to active window over IPC",
                            },
                        ];
                        let sel = modes
                            .iter()
                            .position(|&m| m == config.window.instance_mode)
                            .unwrap_or(0);
                        let out = segmented_control_sized(
                            ui,
                            &segs,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        if let Some(idx) = out.clicked_index {
                            config.window.instance_mode = modes[idx];
                        }
                    });
                    setting_dimensions_row(
                        ui,
                        "Min Window Size",
                        &mut config.window.min_width_pt,
                        380..=1920,
                        &mut config.window.min_height_pt,
                        300..=1440,
                        " pt",
                    );
                    setting_toggle_row(
                        ui,
                        "Session State",
                        &mut config.window.remember_ui_state,
                        "Restore panels & filmstrip",
                    );

                    ui.add_space(6.0);
                    let mut pct = f32::from(config.window.max_screen_pct);
                    labeled_scrubber(
                        ui,
                        &mut pct,
                        &ScrubberSpec {
                            id_salt: "viewer_max_screen_pct",
                            label: "AutoFit Max Screen",
                            min: 50.0,
                            max: 96.0,
                            default_value: 86.0,
                            step: 2.0,
                            decimals: 0,
                            suffix: "%",
                        },
                    );
                    config.window.max_screen_pct = pct.round().clamp(50.0, 96.0) as u8;

                    ui.add_space(10.0);
                    section_heading(ui, "Companion Applications");
                    ui.add_space(4.0);
                    let mut ed_idx = config.apps.editor.mode.as_index();
                    if setting_companion_app_row(
                        ui,
                        "viewer_app_editor",
                        "Image Editor",
                        "Editor Command",
                        "/usr/bin/gimp or command",
                        &mut ed_idx,
                        &mut config.apps.editor.custom_command,
                    ) {
                        browse_companion_role = Some(ViewerCompanionRole::Editor);
                    }
                    config.apps.editor.mode = CompanionAppMode::from_index(ed_idx);

                    let mut mgr_idx = config.apps.manager.mode.as_index();
                    if setting_companion_app_row(
                        ui,
                        "viewer_app_manager",
                        "File / Image Manager",
                        "Manager Command",
                        "dolphin --select {path}",
                        &mut mgr_idx,
                        &mut config.apps.manager.custom_command,
                    ) {
                        browse_companion_role = Some(ViewerCompanionRole::Manager);
                    }
                    config.apps.manager.mode = CompanionAppMode::from_index(mgr_idx);
                }
                2 => {
                    section_heading(ui, "Toolbar Layout & Quick Actions");
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Add one or more Spring items between actions to push the trailing buttons to the right edge; the spring absorbs the leftover width.",
                        )
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                    ui.label(
                        egui::RichText::new(
                            "Pin actions to keep them visible longer when the toolbar runs out of space.",
                        )
                        .size(DesignTokens::TEXT_CAPTION)
                        .color(pal.text_muted),
                    );
                    ui.add_space(6.0);
                    let all_items: Vec<OrganizerItem<'_>> = ViewerQuickActionId::ALL
                        .iter()
                        .map(|&id| OrganizerItem {
                            id: match id {
                                ViewerQuickActionId::Separator => "qa-separator",
                                ViewerQuickActionId::Spring => "qa-spring",
                                ViewerQuickActionId::OpenFile => "qa-open-file",
                                ViewerQuickActionId::OpenFolder => "qa-open-folder",
                                ViewerQuickActionId::Refresh => "qa-refresh",
                                ViewerQuickActionId::ZoomGroup => "qa-zoom-group",
                                ViewerQuickActionId::ZoomIn => "qa-zoom-in",
                                ViewerQuickActionId::ZoomOut => "qa-zoom-out",
                                ViewerQuickActionId::ActualSize => "qa-actual-size",
                                ViewerQuickActionId::FitWindow => "qa-fit-window",
                                ViewerQuickActionId::ActionGroup => "qa-action-group",
                                ViewerQuickActionId::FlipH => "qa-flip-h",
                                ViewerQuickActionId::FlipV => "qa-flip-v",
                                ViewerQuickActionId::NavGroup => "qa-nav-group",
                                ViewerQuickActionId::Prev => "qa-prev",
                                ViewerQuickActionId::Fullscreen => "qa-fullscreen",
                                ViewerQuickActionId::Next => "qa-next",
                                ViewerQuickActionId::RotateLeft => "qa-rotate-left",
                                ViewerQuickActionId::RotateRight => "qa-rotate-right",
                                ViewerQuickActionId::ResetRotate => "qa-reset-rotate",
                                ViewerQuickActionId::ViewModeGroup => "qa-view-mode-group",
                                ViewerQuickActionId::ViewSingle => "qa-view-single",
                                ViewerQuickActionId::ViewDual => "qa-view-dual",
                                ViewerQuickActionId::ViewManhwa => "qa-view-manhwa",
                                ViewerQuickActionId::ReaderOptions => "qa-reader-options",
                                ViewerQuickActionId::Filmstrip => "qa-filmstrip",
                                ViewerQuickActionId::ColorAdjust => "qa-color",
                                ViewerQuickActionId::Info => "qa-info",
                                ViewerQuickActionId::Inspector => "qa-inspector",
                                ViewerQuickActionId::Edit => "qa-edit",
                                ViewerQuickActionId::QuickEdit => "qa-quick-edit",
                                ViewerQuickActionId::Print => "qa-print",
                                ViewerQuickActionId::BackToManager => "qa-back-manager",
                            },
                            label: id.short_label(),
                            icon: Some(viewer_quick_icon(id)),
                            repeatable: matches!(
                                id,
                                ViewerQuickActionId::Separator | ViewerQuickActionId::Spring
                            ),
                        })
                        .collect();
                    let mut active_indices: Vec<usize> = config
                        .quick_actions
                        .active
                        .iter()
                        .filter_map(|id| ViewerQuickActionId::ALL.iter().position(|c| c == id))
                        .collect();
                    let mut pinned_indices: Vec<usize> = config
                        .quick_actions
                        .pinned
                        .iter()
                        .filter_map(|id| ViewerQuickActionId::ALL.iter().position(|c| c == id))
                        .collect();
                    if dual_list_organizer_with_priority(
                        ui,
                        "viewer_quick_actions_org",
                        "All Quick Actions",
                        "Active Toolbar",
                        &all_items,
                        &mut active_indices,
                        Some(&mut pinned_indices),
                        OrganizerHeight::Fill,
                    ) {
                        config.quick_actions.active = active_indices
                            .into_iter()
                            .filter_map(|i| ViewerQuickActionId::ALL.get(i).copied())
                            .collect();
                        config.quick_actions.pinned = pinned_indices
                            .into_iter()
                            .filter_map(|i| ViewerQuickActionId::ALL.get(i).copied())
                            .collect();
                    }
                }
                _ => {
                    section_heading(ui, "Storage I/O & Filmstrip");
                    ui.add_space(6.0);
                    setting_row(ui, "I/O Profile", |ui, ctrl_w| {
                        ComboBox::from_id_salt("viewer_io_mode")
                            .selected_text(io_mode_label(config.io.mode))
                            .width(ctrl_w)
                            .show_ui(ui, |ui| {
                                for mode in [
                                    IoModeSetting::Auto,
                                    IoModeSetting::Fast,
                                    IoModeSetting::Conservative,
                                    IoModeSetting::Manual,
                                ] {
                                    ui.selectable_value(
                                        &mut config.io.mode,
                                        mode,
                                        io_mode_label(mode),
                                    );
                                }
                            });
                    });
                    setting_toggle_row(
                        ui,
                        "Fast Prefetch",
                        &mut config.io.prefetch_enabled,
                        "Preload neighbor in Fast mode",
                    );
                    setting_toggle_row(
                        ui,
                        "Startup Filmstrip",
                        &mut config.filmstrip.default_visible,
                        "Show strip when opening folder",
                    );
                    setting_toggle_row(
                        ui,
                        "Overlay Filmstrip",
                        &mut config.filmstrip.overlay,
                        "Float strip over canvas instead of shrinking viewport",
                    );

                    ui.add_space(6.0);
                    let mut strip_h = f32::from(prefs.tile_height_pt);
                    labeled_scrubber(
                        ui,
                        &mut strip_h,
                        &ScrubberSpec {
                            id_salt: "viewer_filmstrip_h",
                            label: "Filmstrip Height",
                            min: 64.0,
                            max: 180.0,
                            default_value: 96.0,
                            step: 4.0,
                            decimals: 0,
                            suffix: " pt",
                        },
                    );
                    prefs.tile_height_pt = strip_h.round().clamp(64.0, 180.0) as u16;

                    ui.add_space(4.0);
                    let mut tile_mib = f32::from(config.cache.gpu_tile_budget_mib);
                    labeled_scrubber(
                        ui,
                        &mut tile_mib,
                        &ScrubberSpec {
                            id_salt: "viewer_tile_budget",
                            label: "GPU Tile Budget",
                            min: 32.0,
                            max: 256.0,
                            default_value: 96.0,
                            step: 16.0,
                            decimals: 0,
                            suffix: " MiB",
                        },
                    );
                    config.cache.gpu_tile_budget_mib = tile_mib.round().clamp(32.0, 256.0) as u16;
                }
            }
        },
    );

    if custom_picker_open && dlg_resp.is_open && !handled_picker_before {
        let pick_out = color_picker_dialog(
            ctx,
            "viewer_bg_color",
            &mut custom_picker_open,
            &mut draft.prefs.viewport_custom_rgb,
        );
        if pick_out.applied || pick_out.open {
            draft.prefs.viewport_bg = ViewportBackground::Custom;
        }
    }

    prefs.settings_tab = tab_idx;

    if dlg_resp.restore_default_clicked {
        let keep_w = draft.prefs.window_width;
        let keep_h = draft.prefs.window_height;
        let keep_max = draft.prefs.window_maximized;
        let keep_info = draft.prefs.show_info;
        let keep_inspector = draft.prefs.show_inspector;
        let keep_filmstrip = draft.prefs.show_filmstrip;
        let defaults = ViewerConfig::default();
        draft.config = defaults.clone();
        draft.prefs = ViewerUiPrefs {
            window_width: keep_w,
            window_height: keep_h,
            window_maximized: keep_max,
            show_info: keep_info,
            show_inspector: keep_inspector,
            show_filmstrip: keep_filmstrip,
            tile_height_pt: defaults.filmstrip.tile_height_pt,
            show_settings_dialog: true,
            settings_tab: tab_idx,
            ..ViewerUiPrefs::default()
        };
    }

    let mut config_changed = false;
    let mut io_mode_changed = false;

    let mut is_dirty_after = draft_differs_from_live(&draft, &before_prefs, &before_cfg);
    if dlg_resp.restore_default_clicked || is_dirty_after != is_dirty {
        ctx.request_repaint();
    }

    if dlg_resp.apply_clicked || dlg_resp.ok_clicked {
        commit_viewer_draft(prefs, config, &draft);
        io_mode_changed = config.io.mode != before_cfg.io.mode;
        config_changed = is_dirty_after;
        is_dirty_after = false;
        ctx.request_repaint();
    }

    if dlg_resp.cancel_clicked || !dlg_resp.is_open {
        prefs.show_settings_dialog = false;
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, false);
            d.remove::<ViewerSettingsDraft>(draft_id);
        });
    } else {
        prefs.show_settings_dialog = true;
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, custom_picker_open);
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
        semantics.push(ViewportSemanticNode {
            id: "settings-dialog".to_owned(),
            role: "dialog".to_owned(),
            label: "Settings".to_owned(),
            rect: Some(ctx.content_rect()),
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

    SettingsRenderOutcome {
        config_changed,
        io_mode_changed,
        browse_companion_role,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};
    use viewer_protocol::ViewerUiState;

    fn config_path_in_temp_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "photon-settings-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("config.json")
    }

    #[test]
    fn settings_dialog_uses_staged_draft_and_restore_apply_ok_cancel() {
        let ctx = Context::default();
        comp_egui_kit::install_builtin_noto(&ctx);
        let vp = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 640.0));
        let mut prefs = ViewerUiPrefs {
            theme_mode: ThemeMode::Light,
            show_settings_dialog: true,
            ..Default::default()
        };
        let mut config = ViewerConfig::default();

        let run_frame = |events: Vec<egui::Event>,
                         p: &mut ViewerUiPrefs,
                         c: &mut ViewerConfig|
         -> (SettingsRenderOutcome, SemanticCollector) {
            let mut sem = SemanticCollector::default();
            let mut out_res = SettingsRenderOutcome {
                config_changed: false,
                io_mode_changed: false,
                browse_companion_role: None,
            };
            let mut raw = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(vp),
                    events,
                    ..Default::default()
                },
                |ui| {
                    out_res = render_settings_dialog(ui.ctx(), p, c, &mut sem);
                },
            );
            raw.textures_delta.clear();
            (out_res, sem)
        };

        let click_events = |pos: Pos2| {
            vec![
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
            ]
        };

        let node_rect = |sem: &SemanticCollector, id: &str| {
            sem.nodes()
                .iter()
                .find(|n| n.id == id)
                .and_then(|n| n.rect)
                .unwrap_or_else(|| panic!("missing semantic rect for {id}"))
        };

        let mut last_sem = SemanticCollector::default();
        for _ in 0..3 {
            let (_, s) = run_frame(Vec::new(), &mut prefs, &mut config);
            last_sem = s;
        }
        let apply_node = last_sem
            .nodes()
            .iter()
            .find(|n| n.id == "settings-btn-apply")
            .unwrap();
        assert!(!apply_node.enabled, "Apply must start disabled when clean");

        // Restore Default mutates draft ONLY, does NOT save or change live prefs yet
        let restore_pos = node_rect(&last_sem, "settings-btn-restore-default").center();
        let (res_restore, sem_restore) =
            run_frame(click_events(restore_pos), &mut prefs, &mut config);
        assert!(!res_restore.config_changed);
        assert_eq!(prefs.theme_mode, ThemeMode::Light);
        assert!(prefs.show_settings_dialog);
        let apply_after_restore = sem_restore
            .nodes()
            .iter()
            .find(|n| n.id == "settings-btn-apply")
            .unwrap();
        assert!(
            apply_after_restore.enabled,
            "Apply must become enabled after Restore Default modifies draft"
        );

        // Cancel discards staged Restore Default without changing live prefs
        let cancel_pos = node_rect(&sem_restore, "settings-btn-cancel").center();
        let (res_cancel, _) = run_frame(click_events(cancel_pos), &mut prefs, &mut config);
        assert!(!res_cancel.config_changed);
        assert_eq!(prefs.theme_mode, ThemeMode::Light);
        assert!(!prefs.show_settings_dialog);

        // Reopen, click Restore Default, then Apply -> commits defaults & keeps dialog open
        prefs.show_settings_dialog = true;
        for _ in 0..3 {
            let (_, s) = run_frame(Vec::new(), &mut prefs, &mut config);
            last_sem = s;
        }
        let restore_pos2 = node_rect(&last_sem, "settings-btn-restore-default").center();
        let (_, _) = run_frame(click_events(restore_pos2), &mut prefs, &mut config);
        // Settle frame updates rendered Apply button state to enabled
        let (_, sem_r2) = run_frame(Vec::new(), &mut prefs, &mut config);
        let apply_pos = node_rect(&sem_r2, "settings-btn-apply").center();
        let (res_apply, _) = run_frame(click_events(apply_pos), &mut prefs, &mut config);
        assert!(res_apply.config_changed);
        assert_eq!(prefs.theme_mode, ThemeMode::Dark);
        assert!(prefs.show_settings_dialog, "Apply must keep dialog open");

        // Next settle frame after Apply resets Apply back to disabled and keeps dialog open
        let (_, sem_apply) = run_frame(Vec::new(), &mut prefs, &mut config);
        assert!(
            !sem_apply
                .nodes()
                .iter()
                .find(|n| n.id == "settings-btn-apply")
                .unwrap()
                .enabled
        );

        // Toolbar icon size goes through the persisted appearance path: dirty detection,
        // Cancel keeps the live value, Apply persists into `config.json`.
        assert_eq!(
            config.appearance.toolbar_icon_size,
            ToolbarIconSize::default()
        );
        let slider = node_rect(&sem_apply, "select-toolbar-icon-size");
        let scroll_pos = slider.center() - Vec2::new(0.0, 150.0);
        run_frame(
            vec![egui::Event::PointerMoved(scroll_pos)],
            &mut prefs,
            &mut config,
        );
        run_frame(
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: Vec2::new(0.0, -6.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut prefs,
            &mut config,
        );
        let (_, slider_sem) = run_frame(Vec::new(), &mut prefs, &mut config);
        let slider = slider_sem
            .nodes()
            .iter()
            .find(|n| n.id == "select-toolbar-icon-size")
            .unwrap();
        assert!(slider.visible, "{slider:?}");
        let slider = slider.rect.unwrap();
        let start_drag = slider.center();
        let end_drag = Pos2::new(slider.right() - 2.0, slider.center().y);
        run_frame(
            click_events(start_drag).into_iter().take(2).collect(),
            &mut prefs,
            &mut config,
        );
        run_frame(
            vec![egui::Event::PointerMoved(end_drag)],
            &mut prefs,
            &mut config,
        );
        let (_, changed_sem) = run_frame(
            click_events(end_drag).into_iter().skip(2).collect(),
            &mut prefs,
            &mut config,
        );
        assert_eq!(
            changed_sem
                .nodes()
                .iter()
                .find(|n| n.id == "select-toolbar-icon-size")
                .unwrap()
                .value
                .as_deref(),
            Some("256 pt")
        );
        assert_eq!(prefs.toolbar_icon_size, ToolbarIconSize::default());
        let mut committed_prefs = prefs.clone();
        let mut committed_cfg = config.clone();
        let apply = node_rect(&changed_sem, "settings-btn-apply").center();
        let (res_size, _) = run_frame(
            click_events(apply),
            &mut committed_prefs,
            &mut committed_cfg,
        );
        assert!(res_size.config_changed);
        assert_eq!(committed_prefs.toolbar_icon_size, ToolbarIconSize::new(256));
        // Persist through the same path used after Apply in the live app.
        let cfg_path = config_path_in_temp_dir();
        committed_prefs.sync_into_config_and_save(&mut committed_cfg, &cfg_path);
        assert_eq!(
            committed_cfg.appearance.toolbar_icon_size,
            ToolbarIconSize::new(256)
        );
        let reloaded = viewer_host::load_viewer_config(&cfg_path);
        assert_eq!(
            reloaded.appearance.toolbar_icon_size,
            ToolbarIconSize::new(256)
        );
        assert_eq!(
            ViewerUiPrefs::from_config_and_state(&reloaded, &ViewerUiState::default())
                .toolbar_icon_size,
            ToolbarIconSize::new(256)
        );
        // The live config was untouched until Apply (staged draft semantics).
        assert_eq!(
            config.appearance.toolbar_icon_size,
            ToolbarIconSize::default()
        );

        // OK closes cleanly
        let ok_pos = node_rect(&sem_apply, "settings-btn-ok").center();
        let (res_ok, _) = run_frame(
            click_events(ok_pos),
            &mut committed_prefs,
            &mut committed_cfg,
        );
        assert!(!res_ok.config_changed);
        assert!(!committed_prefs.show_settings_dialog);
    }
}
