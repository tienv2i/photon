//! App-local compact modal Settings dialog built directly on [`comp_egui_kit::settings_dialog`],
//! [`comp_egui_kit::segmented_control_sized`], [`comp_egui_kit::preset_color_dropdown`],
//! [`comp_egui_kit::color_picker_dialog`], [`comp_egui_kit::dual_list_organizer`], and clean
//! two-column right-aligned grid rows.

use std::sync::{Arc, Mutex};

use comp_egui_kit::{
    AppearanceSectionOptions, ColorPresetOption, CompanionAppField, DEFAULT_SETTINGS_WIDTH,
    DesignTokens, DialogFooterSpec, FontChoice, Icon, OrganizerHeight, OrganizerItem,
    PluginAvailabilityBadge, PluginManagementEntry, PluginModelDownloadState, PluginModelUiItem,
    PluginParamField, PluginParamKind, PluginParamRule, PluginPythonEnvUi, PluginPythonTaskLogUi,
    PluginsTabControllerOutcome, ScrubberSpec, SegmentOption, active_palette,
    appearance_settings_section, collect_settings_semantic_items, color_picker_dialog,
    companion_apps_section, dual_list_organizer_with_priority, labeled_scrubber,
    plugins_python_env_section, render_plugin_detail_modal_step_with_log, render_plugins_tab_step,
    section_heading, segmented_control_sized, setting_dimensions_row, setting_row,
    setting_toggle_row, settings_dialog,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{ComboBox, Context, Id};
use fw_protocol::CompanionAppMode;
use fw_protocol::plugin::PluginTargetApp;
use fw_shell::plugin::{
    ModelDownloadProgress, PluginExtensionCatalog, PluginSettingsHost, spawn_create_shared_venv,
    spawn_install_plugin_packages, spawn_refresh_python_packages,
};
use viewer_protocol::plugin::VIEWER_HOST_CAPABILITIES;
use viewer_protocol::{
    HudAnchor, HudVisibility, IoModeSetting, StartupOpenMode, StartupWindowFitMode,
    ToolbarIconSize, ToolbarPlacement, ViewerConfig, ViewerQuickActionId, ViewerQuickSlot,
    ViewportBackground, WindowInstanceMode,
};

use crate::ui_prefs::ViewerUiPrefs;

fn viewer_plugins_host(ctx: &Context) -> Arc<Mutex<PluginSettingsHost>> {
    let host_id = Id::unique("viewer_plugins_settings_host");
    if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<PluginSettingsHost>>>(host_id)) {
        return existing;
    }
    let caps: Vec<String> = VIEWER_HOST_CAPABILITIES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let profile = fw_storage::Profile::resolve(None, None, "PHOTON_VIEWER")
        .ok()
        .and_then(|p| matches!(p, fw_storage::Profile::Dev).then_some("dev"));
    let host = Arc::new(Mutex::new(PluginSettingsHost::new_for_app(
        profile,
        Some(PluginTargetApp::Viewer),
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
    host_arc: &Arc<Mutex<PluginSettingsHost>>,
    out: &PluginsTabControllerOutcome,
) -> (bool, bool, bool) {
    let mut changed = false;
    let mut need_async_refresh = false;
    let repaint_cb: Arc<dyn Fn() + Send + Sync> = {
        let repaint_ctx = ctx.clone();
        Arc::new(move || repaint_ctx.request_repaint())
    };
    {
        let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        if out.refresh_clicked {
            host.ensure_discovered(true);
            need_async_refresh = true;
            changed = true;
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
        if let Some(ref global_py) = out.save_global_python_bin {
            host.set_global_python_bin(global_py.clone());
            need_async_refresh = true;
            changed = true;
        }
        if let Some((ref pid, ref py_override)) = out.save_plugin_python_bin {
            host.set_plugin_python_bin(pid, py_override.clone());
            need_async_refresh = true;
            changed = true;
        }
        if out.dismiss_python_log_clicked {
            host.clear_python_task_log();
            changed = true;
        }
        if out.cancel_python_task_clicked {
            host.cancel_python_task();
            changed = true;
        }
    }
    if need_async_refresh {
        spawn_refresh_python_packages(Arc::clone(host_arc), Arc::clone(&repaint_cb));
    }
    if out.create_shared_venv_clicked {
        spawn_create_shared_venv(Arc::clone(host_arc), Arc::clone(&repaint_cb));
        changed = true;
    }
    if let Some((ref pid, ref pkgs)) = out.install_plugin_packages {
        spawn_install_plugin_packages(
            Arc::clone(host_arc),
            pid.clone(),
            pkgs.clone(),
            Arc::clone(&repaint_cb),
        );
        changed = true;
    }
    if changed {
        ctx.request_repaint();
    }
    (
        out.install_clicked,
        out.browse_global_python_clicked,
        changed,
    )
}

/// Persist a global Python interpreter chosen via the OS file picker.
pub fn apply_picked_global_python_bin(ctx: &Context, path: &std::path::Path) {
    let host_arc = viewer_plugins_host(ctx);
    {
        let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        host.ensure_discovered(false);
        host.set_global_python_bin(Some(path.to_string_lossy().into_owned()));
    }
    let repaint_ctx = ctx.clone();
    spawn_refresh_python_packages(host_arc, Arc::new(move || repaint_ctx.request_repaint()));
    ctx.request_repaint();
}

/// Install a plugin folder chosen via the OS folder picker into the shared user plugins directory.
pub fn apply_picked_plugin_install(ctx: &Context, path: &std::path::Path) -> bool {
    let host_arc = viewer_plugins_host(ctx);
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

/// Apply a `.ttf`/`.otf` font file picked via OS file chooser into the open Settings draft.
pub fn apply_picked_custom_font_to_draft(ctx: &Context, path: String) {
    let draft_id = Id::unique("viewer_settings_draft_state");
    ctx.data_mut(|d| {
        if let Some(mut draft) = d.get_temp::<ViewerSettingsDraft>(draft_id) {
            draft.prefs.font_choice = FontChoice::CustomFile;
            draft.prefs.custom_font_path = Some(path);
            d.insert_temp(draft_id, draft);
        }
    });
}

#[derive(Clone)]
struct ViewerSettingsDraft {
    prefs: ViewerUiPrefs,
    config: ViewerConfig,
}

fn normalized_viewer_cfg(prefs: &ViewerUiPrefs, cfg: &ViewerConfig) -> ViewerConfig {
    let mut out = cfg.clone();
    prefs.apply_appearance_to(&mut out.appearance);
    out.filmstrip.tile_height_pt = prefs.tile_height_pt.clamp(64, 180);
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
        || draft.prefs.toolbar_icon_size != live_prefs.toolbar_icon_size
        || draft.prefs.toolbar != live_prefs.toolbar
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
    prefs.toolbar = draft.prefs.toolbar.sanitized();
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
    pub browse_custom_font: bool,
    pub browse_install_plugin: bool,
    pub browse_global_python: bool,
    pub plugins_changed: bool,
}

const SETTINGS_TABS: [(&str, &str); 5] = [
    ("appearance", "Appearance"),
    ("window", "Window & Startup"),
    ("quick_actions", "Quick Actions"),
    ("performance", "I/O & Cache"),
    ("plugins", "Plugins"),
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
        let mut noop = PluginsTabControllerOutcome::default();
        render_plugin_detail_modal_step_with_log(ctx, false, &[], None, &mut noop);
        ctx.data_mut(|d| {
            d.insert_temp(picker_open_id, false);
            d.remove::<ViewerSettingsDraft>(draft_id);
        });
        return SettingsRenderOutcome {
            config_changed: false,
            io_mode_changed: false,
            browse_companion_role: None,
            browse_custom_font: false,
            browse_install_plugin: false,
            browse_global_python: false,
            plugins_changed: false,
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
    let mut browse_custom_font = false;
    let mut plugins_out = PluginsTabControllerOutcome::default();
    let (
        plugin_entries,
        plugin_rejected,
        plugin_notice,
        plugin_extensions,
        plugin_python_env,
        plugins_active,
        need_initial_probe,
    ) = {
        let host_arc = viewer_plugins_host(ctx);
        let mut host = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        let active = tab_idx == 2 || tab_idx == 4 || host.registry().is_some();
        if active {
            let was_none = host.registry().is_none();
            host.ensure_discovered(false);
            let (entries, rejected, notice) = plugin_entries_from_host(&host);
            let ext = host.project_extensions(PluginTargetApp::Viewer);
            let (eff_py, cfg_py, venv_ok, venv_dir) = host.python_env_status();
            let raw_log = host.python_task_log();
            let task_log_ui = PluginPythonTaskLogUi {
                active: raw_log.active,
                title: raw_log.title,
                lines: raw_log.lines,
                finished_ok: raw_log.finished_ok,
                summary: raw_log.summary,
            };
            let py_env = PluginPythonEnvUi {
                effective_python: eff_py,
                configured_python: cfg_py,
                shared_venv_exists: venv_ok,
                shared_venv_path: venv_dir,
                busy: host.is_python_task_busy(),
                task_log: task_log_ui.should_show().then_some(task_log_ui),
            };
            (entries, rejected, notice, ext, py_env, true, was_none)
        } else {
            (
                Vec::new(),
                None,
                None,
                PluginExtensionCatalog::empty(PluginTargetApp::Viewer),
                PluginPythonEnvUi::default(),
                false,
                false,
            )
        }
    };
    if need_initial_probe {
        let host_arc = viewer_plugins_host(ctx);
        let repaint_ctx = ctx.clone();
        spawn_refresh_python_packages(host_arc, Arc::new(move || repaint_ctx.request_repaint()));
    }
    if plugins_active {
        render_plugin_detail_modal_step_with_log(
            ctx,
            true,
            &plugin_entries,
            plugin_python_env.task_log.as_ref(),
            &mut plugins_out,
        );
    }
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
                    let mut common = prefs.common_prefs();
                    let app_out = appearance_settings_section(
                        ui,
                        &mut common,
                        &AppearanceSectionOptions {
                            background_label: Some("Viewport Background"),
                            background_presets: &bg_opts,
                            background_selected_idx: sel_idx,
                            background_custom_rgb: prefs.viewport_custom_rgb,
                            toolbar_icon_size_pt: Some(prefs.toolbar_icon_size.button_side_pt()),
                            show_gpu_acceleration: true,
                            min_window_spec: None,
                        },
                    );
                    prefs.apply_common_prefs(&common);
                    if let Some(idx) = app_out.selected_bg_idx
                        && let Some(&bg) = ViewportBackground::ALL.get(idx)
                    {
                        prefs.viewport_bg = bg;
                    }
                    if app_out.open_bg_color_picker {
                        custom_picker_open = true;
                    }
                    if app_out.browse_custom_font {
                        browse_custom_font = true;
                    }
                    if let Some(new_pt) = app_out.toolbar_icon_size_pt {
                        prefs.toolbar_icon_size = ToolbarIconSize::new(new_pt.round() as u16);
                    }
                    semantics.push(ViewportSemanticNode {
                        id: "settings-viewport-bg".to_owned(),
                        role: "combobox".to_owned(),
                        label: "Viewport Background".to_owned(),
                        rect: app_out.bg_button_rect,
                        enabled: true,
                        selected: false,
                        visible: true,
                        value: Some(prefs.viewport_bg.label().to_owned()),
                    });
                    if let Some(cust_r) = app_out.bg_custom_item_rect {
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
                    if let Some(slider_r) = app_out.toolbar_icon_size_rect {
                        semantics.push(ViewportSemanticNode {
                            id: "select-toolbar-icon-size".to_owned(),
                            role: "slider".to_owned(),
                            label: "Toolbar Icon Size".to_owned(),
                            rect: Some(slider_r),
                            enabled: true,
                            selected: false,
                            visible: ui.is_rect_visible(slider_r),
                            value: Some(format!("{} pt", prefs.toolbar_icon_size.points())),
                        });
                    }

                    ui.add_space(6.0);
                    section_heading(ui, "Toolbar & HUD");
                    ui.add_space(4.0);

                    let mut placement_rect = None;
                    setting_row(ui, "Toolbar Placement", |ui, ctrl_w| {
                        let opts = [
                            SegmentOption {
                                id: "tb-place-top",
                                label: "Top",
                                icon: None,
                                tooltip: "Dock toolbar at top edge",
                            },
                            SegmentOption {
                                id: "tb-place-bottom",
                                label: "Bottom",
                                icon: None,
                                tooltip: "Dock toolbar above bottom status bar",
                            },
                            SegmentOption {
                                id: "tb-place-hud",
                                label: "HUD",
                                icon: None,
                                tooltip: "Floating translucent HUD toolbar pill",
                            },
                        ];
                        let sel = ToolbarPlacement::ALL
                            .iter()
                            .position(|&p| p == prefs.toolbar.placement)
                            .unwrap_or(0);
                        let res = segmented_control_sized(
                            ui,
                            &opts,
                            sel,
                            ctrl_w,
                            DesignTokens::CONTROL_HEIGHT,
                        );
                        placement_rect = Some(res.group_rect);
                        if let Some(idx) = res.clicked_index
                            && let Some(&next_p) = ToolbarPlacement::ALL.get(idx)
                        {
                            prefs.toolbar.placement = next_p;
                        }
                    });
                    semantics.push(ViewportSemanticNode {
                        id: "settings-toolbar-placement".to_owned(),
                        role: "radiogroup".to_owned(),
                        label: "Toolbar Placement".to_owned(),
                        rect: placement_rect,
                        enabled: true,
                        selected: false,
                        visible: placement_rect.is_some_and(|r| ui.is_rect_visible(r)),
                        value: Some(prefs.toolbar.placement.label().to_owned()),
                    });

                    let hud_active = prefs.toolbar.placement == ToolbarPlacement::Hud;
                    ui.add_enabled_ui(hud_active, |ui| {
                        let mut anchor_rect = None;
                        setting_row(ui, "HUD Anchor", |ui, ctrl_w| {
                            let cb = ComboBox::from_id_salt("viewer_hud_anchor")
                                .selected_text(prefs.toolbar.hud_anchor.label())
                                .width(ctrl_w)
                                .show_ui(ui, |ui| {
                                    for &anc in &HudAnchor::ALL {
                                        ui.selectable_value(
                                            &mut prefs.toolbar.hud_anchor,
                                            anc,
                                            anc.label(),
                                        );
                                    }
                                });
                            anchor_rect = Some(cb.response.rect);
                        });
                        semantics.push(ViewportSemanticNode {
                            id: "select-hud-anchor".to_owned(),
                            role: "combobox".to_owned(),
                            label: "HUD Anchor".to_owned(),
                            rect: anchor_rect,
                            enabled: hud_active,
                            selected: false,
                            visible: anchor_rect.is_some_and(|r| ui.is_rect_visible(r)),
                            value: Some(prefs.toolbar.hud_anchor.label().to_owned()),
                        });

                        let mut vis_rect = None;
                        setting_row(ui, "HUD Visibility", |ui, ctrl_w| {
                            let vis_opts = [
                                SegmentOption {
                                    id: "hud-vis-autohide",
                                    label: "Auto-hide",
                                    icon: None,
                                    tooltip: "Hide HUD after idle delay",
                                },
                                SegmentOption {
                                    id: "hud-vis-always",
                                    label: "Always",
                                    icon: None,
                                    tooltip: "Keep HUD floating pill visible",
                                },
                            ];
                            let sel = HudVisibility::ALL
                                .iter()
                                .position(|&v| v == prefs.toolbar.hud_visibility)
                                .unwrap_or(0);
                            let res = segmented_control_sized(
                                ui,
                                &vis_opts,
                                sel,
                                ctrl_w,
                                DesignTokens::CONTROL_HEIGHT,
                            );
                            vis_rect = Some(res.group_rect);
                            if let Some(idx) = res.clicked_index
                                && let Some(&next_v) = HudVisibility::ALL.get(idx)
                            {
                                prefs.toolbar.hud_visibility = next_v;
                            }
                        });
                        semantics.push(ViewportSemanticNode {
                            id: "settings-hud-visibility".to_owned(),
                            role: "radiogroup".to_owned(),
                            label: "HUD Visibility".to_owned(),
                            rect: vis_rect,
                            enabled: hud_active,
                            selected: false,
                            visible: vis_rect.is_some_and(|r| ui.is_rect_visible(r)),
                            value: Some(prefs.toolbar.hud_visibility.label().to_owned()),
                        });

                        let mut delay_ms = f32::from(prefs.toolbar.hud_auto_hide_ms);
                        let delay_r = labeled_scrubber(
                            ui,
                            &mut delay_ms,
                            &ScrubberSpec {
                                id_salt: "viewer_hud_hide_delay",
                                label: "Auto-hide Delay",
                                min: 300.0,
                                max: 5000.0,
                                default_value: 900.0,
                                step: 50.0,
                                decimals: 0,
                                suffix: " ms",
                            },
                        );
                        prefs.toolbar.hud_auto_hide_ms =
                            delay_ms.round().clamp(300.0, 5000.0) as u16;
                        semantics.record_response(
                            "settings-hud-delay",
                            "slider",
                            "Auto-hide Delay",
                            &delay_r,
                            false,
                            Some(format!("{} ms", prefs.toolbar.hud_auto_hide_ms)),
                        );

                        let chip_r = setting_toggle_row(
                            ui,
                            "HUD Info Chip",
                            &mut prefs.toolbar.hud_show_info_chip,
                            "Show filename & zoom pill inside HUD",
                        );
                        semantics.record_response(
                            "toggle-hud-info-chip",
                            "switch",
                            "HUD Info Chip",
                            &chip_r,
                            prefs.toolbar.hud_show_info_chip,
                            None,
                        );
                    });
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
                    let mut mgr_idx = config.apps.manager.mode.as_index();
                    let clicked_companion = companion_apps_section(
                        ui,
                        &mut [
                            CompanionAppField {
                                id_salt: "viewer_app_editor",
                                label: "Image Editor",
                                custom_label: "Editor Command",
                                hint: "/usr/bin/gimp or command",
                                mode_idx: &mut ed_idx,
                                custom_command: &mut config.apps.editor.custom_command,
                            },
                            CompanionAppField {
                                id_salt: "viewer_app_manager",
                                label: "File / Image Manager",
                                custom_label: "Manager Command",
                                hint: "dolphin --select {path}",
                                mode_idx: &mut mgr_idx,
                                custom_command: &mut config.apps.manager.custom_command,
                            },
                        ],
                    );
                    if clicked_companion == Some(0) {
                        browse_companion_role = Some(ViewerCompanionRole::Editor);
                    } else if clicked_companion == Some(1) {
                        browse_companion_role = Some(ViewerCompanionRole::Manager);
                    }
                    config.apps.editor.mode = CompanionAppMode::from_index(ed_idx);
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
                    struct ViewerOrgCatalogEntry {
                        slot: ViewerQuickSlot,
                        id: String,
                        label: String,
                        icon: Option<Icon>,
                        repeatable: bool,
                    }

                    let builtin_id = |id: ViewerQuickActionId| match id {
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
                    };

                    let mut catalog: Vec<ViewerOrgCatalogEntry> = ViewerQuickActionId::ALL
                        .iter()
                        .map(|&id| ViewerOrgCatalogEntry {
                            slot: ViewerQuickSlot::Builtin(id),
                            id: builtin_id(id).to_owned(),
                            label: id.short_label().to_owned(),
                            icon: Some(viewer_quick_icon(id)),
                            repeatable: matches!(
                                id,
                                ViewerQuickActionId::Separator | ViewerQuickActionId::Spring
                            ),
                        })
                        .collect();
                    for qa in &plugin_extensions.quick_actions {
                        let slot = ViewerQuickSlot::Plugin(qa.slot_token.clone());
                        if !catalog.iter().any(|c| c.slot == slot) {
                            catalog.push(ViewerOrgCatalogEntry {
                                slot,
                                id: format!("qa-{}", qa.unique_id),
                                label: format!("{} ({})", qa.spec.label, qa.plugin_name),
                                icon: Some(
                                    qa.spec
                                        .icon
                                        .as_deref()
                                        .and_then(Icon::from_token)
                                        .unwrap_or(Icon::Grid),
                                ),
                                repeatable: false,
                            });
                        }
                    }
                    for slot in config
                        .quick_actions
                        .active
                        .iter()
                        .chain(config.quick_actions.pinned.iter())
                    {
                        if let ViewerQuickSlot::Plugin(tok) = slot
                            && !catalog.iter().any(|c| &c.slot == slot)
                        {
                            let tok_str = tok.to_token_string();
                            catalog.push(ViewerOrgCatalogEntry {
                                slot: slot.clone(),
                                id: format!("qa-{tok_str}"),
                                label: tok_str,
                                icon: Some(Icon::Grid),
                                repeatable: false,
                            });
                        }
                    }

                    let all_items: Vec<OrganizerItem<'_>> = catalog
                        .iter()
                        .map(|entry| OrganizerItem {
                            id: entry.id.as_str(),
                            label: entry.label.as_str(),
                            icon: entry.icon,
                            repeatable: entry.repeatable,
                        })
                        .collect();
                    let mut active_indices: Vec<usize> = config
                        .quick_actions
                        .active
                        .iter()
                        .filter_map(|slot| catalog.iter().position(|c| &c.slot == slot))
                        .collect();
                    let mut pinned_indices: Vec<usize> = config
                        .quick_actions
                        .pinned
                        .iter()
                        .filter_map(|slot| catalog.iter().position(|c| &c.slot == slot))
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
                            .filter_map(|i| catalog.get(i).map(|c| c.slot.clone()))
                            .collect();
                        config.quick_actions.pinned = pinned_indices
                            .into_iter()
                            .filter_map(|i| catalog.get(i).map(|c| c.slot.clone()))
                            .collect();
                    }
                }
                3 => {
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
                4 => {
                    plugins_python_env_section(ui, &plugin_python_env, &mut plugins_out);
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
        let tab_labels: Vec<&str> = SETTINGS_TABS.iter().map(|(_, label)| *label).collect();
        for item in collect_settings_semantic_items(
            "Settings",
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

    let (browse_install_plugin, browse_global_python, plugins_changed) = {
        let host_arc = viewer_plugins_host(ctx);
        dispatch_plugins_outcome(ctx, &host_arc, &plugins_out)
    };

    SettingsRenderOutcome {
        config_changed,
        io_mode_changed,
        browse_companion_role,
        browse_custom_font,
        browse_install_plugin,
        browse_global_python,
        plugins_changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comp_egui_kit::ThemeMode;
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
                browse_custom_font: false,
                browse_install_plugin: false,
                browse_global_python: false,
                plugins_changed: false,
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
        let dlg_rect = node_rect(&last_sem, "settings-dialog");
        let last_tab_rect = node_rect(&last_sem, "settings-tab-4");
        assert!(
            last_tab_rect.right() <= dlg_rect.right() - 8.0,
            "5th Settings tab ({:?}) must fit inside dialog ({:?}) without truncation",
            last_tab_rect,
            dlg_rect
        );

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

    #[test]
    fn toolbar_hud_draft_differs_applies_and_restores_defaults() {
        let mut live_prefs = ViewerUiPrefs::default();
        let mut live_cfg = ViewerConfig::default();
        let mut draft = ViewerSettingsDraft {
            prefs: live_prefs.clone(),
            config: live_cfg.clone(),
        };
        assert!(!draft_differs_from_live(&draft, &live_prefs, &live_cfg));

        for mutate in [
            Box::new(|d: &mut ViewerSettingsDraft| {
                d.prefs.toolbar.placement = ToolbarPlacement::Hud;
            }) as Box<dyn FnOnce(&mut ViewerSettingsDraft)>,
            Box::new(|d: &mut ViewerSettingsDraft| {
                d.prefs.toolbar.hud_anchor = HudAnchor::BottomCenter;
            }),
            Box::new(|d: &mut ViewerSettingsDraft| {
                d.prefs.toolbar.hud_visibility = HudVisibility::Always;
            }),
            Box::new(|d: &mut ViewerSettingsDraft| {
                d.prefs.toolbar.hud_auto_hide_ms = 1400;
            }),
            Box::new(|d: &mut ViewerSettingsDraft| {
                d.prefs.toolbar.hud_show_info_chip = true;
            }),
        ] {
            let mut d = draft.clone();
            mutate(&mut d);
            assert!(draft_differs_from_live(&d, &live_prefs, &live_cfg));
        }

        draft.prefs.toolbar = viewer_protocol::ToolbarConfig {
            placement: ToolbarPlacement::Hud,
            hud_anchor: HudAnchor::BottomLeft,
            hud_visibility: HudVisibility::Always,
            hud_auto_hide_ms: 1500,
            hud_show_info_chip: true,
        };
        commit_viewer_draft(&mut live_prefs, &mut live_cfg, &draft);
        assert_eq!(live_cfg.appearance.toolbar, draft.prefs.toolbar);
        assert!(!draft_differs_from_live(&draft, &live_prefs, &live_cfg));
    }
}
