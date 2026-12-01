//! Shared Appearance & Companion Apps settings building blocks and common UI preferences
//! (`comp-egui-kit` L2 — zero `fw-*` dependencies).

use std::path::PathBuf;

use egui::{Rect, RichText, Ui};

use crate::dialogs::{DialogAction, SettingsDialogResponse};
use crate::dpi::{FONT_SCALE_PCT_MAX, FONT_SCALE_PCT_MIN, UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN};
use crate::fonts::{FontChoice, FontSourcePolicy};
use crate::theme::{AntiAliasingMode, DesignTokens, ThemeMode, active_palette};
use crate::widgets::{
    ColorPresetOption, InputActionSizing, ScrubberSpec, SegmentOption, labeled_scrubber,
    preset_color_dropdown, section_heading, segmented_control_sized, setting_companion_app_row,
    setting_dimensions_row, setting_input_action_row, setting_row, setting_toggle_row,
};

pub const DEFAULT_SETTINGS_WIDTH: f32 = 620.0;

/// Common GUI presentation preferences shared across Viewer, Manager, and Editor.
#[derive(Debug, Clone, PartialEq)]
pub struct CommonUiPrefs {
    pub theme_mode: ThemeMode,
    pub ui_scale_pct: u16,
    pub font_scale_pct: u16,
    pub font_choice: FontChoice,
    pub custom_font_path: String,
    pub custom_mono_font_path: String,
    pub use_svg_icons: bool,
    pub hardware_acceleration: bool,
    pub anti_aliasing: AntiAliasingMode,
}

impl Default for CommonUiPrefs {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            ui_scale_pct: 100,
            font_scale_pct: 100,
            font_choice: FontChoice::BuiltinNoto,
            custom_font_path: String::new(),
            custom_mono_font_path: String::new(),
            use_svg_icons: false,
            hardware_acceleration: true,
            anti_aliasing: AntiAliasingMode::Smooth,
        }
    }
}

impl CommonUiPrefs {
    /// Resolve the active [`FontSourcePolicy`] without eager OS font cache scanning unless opted in.
    pub fn font_policy(&self) -> FontSourcePolicy {
        let prop = (!self.custom_font_path.trim().is_empty())
            .then(|| PathBuf::from(self.custom_font_path.trim()));
        let mono = (!self.custom_mono_font_path.trim().is_empty())
            .then(|| PathBuf::from(self.custom_mono_font_path.trim()));
        if self.font_choice == FontChoice::CustomFile || prop.is_some() || mono.is_some() {
            if prop.is_some() || mono.is_some() {
                return FontSourcePolicy::CustomFontFiles {
                    proportional_path: prop,
                    monospace_path: mono,
                };
            }
            return FontSourcePolicy::BuiltinNotoOnly;
        }
        match self.font_choice {
            FontChoice::BuiltinNoto | FontChoice::BuiltinSans | FontChoice::CustomFile => {
                FontSourcePolicy::BuiltinNotoOnly
            }
            other => FontSourcePolicy::SystemCatalog { choice: other },
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppearanceSectionOptions<'a> {
    pub background_label: Option<&'a str>,
    pub background_presets: &'a [ColorPresetOption<'a>],
    pub background_selected_idx: usize,
    pub background_custom_rgb: [u8; 3],
    pub toolbar_icon_size_pt: Option<f32>,
    pub show_gpu_acceleration: bool,
    pub min_window_spec: Option<MinWindowFields>,
}

impl<'a> Default for AppearanceSectionOptions<'a> {
    fn default() -> Self {
        Self {
            background_label: None,
            background_presets: &[],
            background_selected_idx: 0,
            background_custom_rgb: [30, 30, 34],
            toolbar_icon_size_pt: None,
            show_gpu_acceleration: true,
            min_window_spec: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MinWindowFields {
    pub label: &'static str,
    pub width_pt: u32,
    pub width_range: std::ops::RangeInclusive<u32>,
    pub height_pt: u32,
    pub height_range: std::ops::RangeInclusive<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct AppearanceSectionOutcome {
    pub selected_bg_idx: Option<usize>,
    pub open_bg_color_picker: bool,
    pub bg_button_rect: Option<Rect>,
    pub bg_custom_item_rect: Option<Rect>,
    pub browse_custom_font: bool,
    pub toolbar_icon_size_pt: Option<f32>,
    pub toolbar_icon_size_rect: Option<Rect>,
    pub min_window_size_pt: Option<[u32; 2]>,
}

/// Shared Appearance settings UI section (`Theme`, `UI/Font Scale`, `Font + CustomFile Browse`,
/// optional Background dropdown, optional Toolbar Icon Size, `SVG Icons`, `GPU Acceleration`,
/// `Anti-Aliasing` with `"High Quality"` label, optional `Min Window Size`).
pub fn appearance_settings_section(
    ui: &mut Ui,
    common: &mut CommonUiPrefs,
    opts: &AppearanceSectionOptions<'_>,
) -> AppearanceSectionOutcome {
    let pal = active_palette(ui.ctx());
    let mut outcome = AppearanceSectionOutcome::default();

    section_heading(ui, "Theme & Surface");
    setting_row(ui, "Theme", |ui, ctrl_w| {
        let themes = [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System];
        let segs = [
            SegmentOption {
                id: "theme-light",
                label: "Light",
                icon: None,
                tooltip: "Studio Light theme",
            },
            SegmentOption {
                id: "theme-dark",
                label: "Dark",
                icon: None,
                tooltip: "Studio Dark theme",
            },
            SegmentOption {
                id: "theme-system",
                label: "System",
                icon: None,
                tooltip: "Follow OS theme",
            },
        ];
        let idx = themes
            .iter()
            .position(|&m| m == common.theme_mode)
            .unwrap_or(1);
        let seg_out = segmented_control_sized(ui, &segs, idx, ctrl_w, DesignTokens::CONTROL_HEIGHT);
        if let Some(clicked) = seg_out.clicked_index {
            common.theme_mode = themes[clicked];
        }
    });

    if let Some(bg_label) = opts.background_label
        && !opts.background_presets.is_empty()
    {
        setting_row(ui, bg_label, |ui, ctrl_w| {
            let bg_out = preset_color_dropdown(
                ui,
                "shared_settings_bg_color",
                opts.background_presets,
                opts.background_selected_idx,
                opts.background_custom_rgb,
                ctrl_w,
            );
            outcome.selected_bg_idx = bg_out.selected_index;
            outcome.open_bg_color_picker = bg_out.open_custom_picker;
            outcome.bg_button_rect = bg_out.button_rect;
            outcome.bg_custom_item_rect = bg_out.custom_item_rect;
        });
    }

    ui.add_space(4.0);
    section_heading(ui, "Scale & Typography");
    let mut ui_scale_f = f32::from(common.ui_scale_pct);
    if labeled_scrubber(
        ui,
        &mut ui_scale_f,
        &ScrubberSpec {
            id_salt: "shared_ui_scale",
            label: "UI Scale",
            min: f32::from(UI_SCALE_PCT_MIN),
            max: f32::from(UI_SCALE_PCT_MAX),
            default_value: 100.0,
            step: 5.0,
            decimals: 0,
            suffix: "%",
        },
    )
    .changed()
    {
        common.ui_scale_pct = (ui_scale_f.round() as u16).clamp(UI_SCALE_PCT_MIN, UI_SCALE_PCT_MAX);
    }

    let mut font_scale_f = f32::from(common.font_scale_pct);
    if labeled_scrubber(
        ui,
        &mut font_scale_f,
        &ScrubberSpec {
            id_salt: "shared_font_scale",
            label: "Font Scale",
            min: f32::from(FONT_SCALE_PCT_MIN),
            max: f32::from(FONT_SCALE_PCT_MAX),
            default_value: 100.0,
            step: 5.0,
            decimals: 0,
            suffix: "%",
        },
    )
    .changed()
    {
        common.font_scale_pct =
            (font_scale_f.round() as u16).clamp(FONT_SCALE_PCT_MIN, FONT_SCALE_PCT_MAX);
    }

    setting_row(ui, "UI Font", |ui, ctrl_w| {
        egui::ComboBox::from_id_salt("shared_font_choice_combo")
            .width(ctrl_w)
            .selected_text(common.font_choice.label())
            .show_ui(ui, |ui| {
                for &choice in &FontChoice::ALL {
                    ui.selectable_value(&mut common.font_choice, choice, choice.label());
                }
            });
    });

    if common.font_choice == FontChoice::CustomFile {
        let row = setting_input_action_row(
            ui,
            "shared_custom_font_row",
            "Font File",
            &mut common.custom_font_path,
            "Path to .ttf / .otf font file…",
            InputActionSizing::Fluid,
            "Browse…",
            None,
            true,
        );
        if row.action.clicked() {
            outcome.browse_custom_font = true;
        }
    }

    if let Some(mut icon_px) = opts.toolbar_icon_size_pt {
        let icon_resp = labeled_scrubber(
            ui,
            &mut icon_px,
            &ScrubberSpec {
                id_salt: "shared_toolbar_icon_size",
                label: "Toolbar Icon Size",
                min: 20.0,
                max: 256.0,
                default_value: 28.0,
                step: 1.0,
                decimals: 0,
                suffix: " px",
            },
        );
        outcome.toolbar_icon_size_rect = Some(icon_resp.rect);
        if icon_resp.changed() {
            outcome.toolbar_icon_size_pt = Some(icon_px);
        }
    }

    ui.add_space(4.0);
    section_heading(ui, "Rendering & Window");
    setting_toggle_row(
        ui,
        "SVG Vector Icons",
        &mut common.use_svg_icons,
        "Render vector SVG glyphs for toolbar icons",
    );
    if opts.show_gpu_acceleration {
        setting_toggle_row(
            ui,
            "GPU Acceleration",
            &mut common.hardware_acceleration,
            "Use hardware OpenGL backend when available (restart required)",
        );
    }
    setting_row(ui, "Anti-Aliasing", |ui, ctrl_w| {
        let aa_modes = [
            AntiAliasingMode::Off,
            AntiAliasingMode::Smooth,
            AntiAliasingMode::HighQuality,
        ];
        let aa_segs = [
            SegmentOption {
                id: "aa-off",
                label: "Off",
                icon: None,
                tooltip: "Disable feathering (crisp pixel edges)",
            },
            SegmentOption {
                id: "aa-smooth",
                label: "Smooth",
                icon: None,
                tooltip: "Standard UI/canvas anti-aliasing",
            },
            SegmentOption {
                id: "aa-hq",
                label: "High Quality",
                icon: None,
                tooltip: "Wider feathering filter (restart required for full pipeline)",
            },
        ];
        let idx = aa_modes
            .iter()
            .position(|&m| m == common.anti_aliasing)
            .unwrap_or(1);
        let seg_out =
            segmented_control_sized(ui, &aa_segs, idx, ctrl_w, DesignTokens::CONTROL_HEIGHT);
        if let Some(clicked) = seg_out.clicked_index {
            common.anti_aliasing = aa_modes[clicked];
        }
    });
    ui.label(
        RichText::new("Hardware Acceleration and High Quality AA changes apply after restart.")
            .small()
            .color(pal.text_muted),
    );

    if let Some(mw) = &opts.min_window_spec {
        let mut w = mw.width_pt;
        let mut h = mw.height_pt;
        if setting_dimensions_row(
            ui,
            mw.label,
            &mut w,
            mw.width_range.clone(),
            &mut h,
            mw.height_range.clone(),
            " pt",
        ) {
            outcome.min_window_size_pt = Some([w, h]);
        }
    }

    outcome
}

/// One row descriptor for [`companion_apps_section`].
pub struct CompanionAppField<'a> {
    pub id_salt: &'a str,
    pub label: &'a str,
    pub custom_label: &'a str,
    pub hint: &'a str,
    pub mode_idx: &'a mut usize,
    pub custom_command: &'a mut Option<String>,
}

/// Shared Companion Apps section returning the index of whichever row's `Browse…` button was clicked.
pub fn companion_apps_section(ui: &mut Ui, fields: &mut [CompanionAppField<'_>]) -> Option<usize> {
    let mut clicked = None;
    for (idx, field) in fields.iter_mut().enumerate() {
        if setting_companion_app_row(
            ui,
            field.id_salt,
            field.label,
            field.custom_label,
            field.hint,
            field.mode_idx,
            field.custom_command,
        ) {
            clicked = Some(idx);
        }
    }
    clicked
}

/// Standardized semantic descriptor emitted by Settings dialogs across Viewer, Manager, and Editor.
#[derive(Debug, Clone)]
pub struct SettingsSemanticItem {
    pub id: String,
    pub role: &'static str,
    pub label: String,
    pub rect: Rect,
    pub enabled: bool,
    pub selected: bool,
    pub value: Option<String>,
}

/// Build the unified set of semantic nodes for any [`settings_dialog`] response:
/// - `settings-dialog` (with real `dialog_rect`)
/// - `settings-tab-{idx}`
/// - `settings-btn-{restore-default,ok,cancel,apply}`
pub fn collect_settings_semantic_items(
    dialog_label: &str,
    response: &SettingsDialogResponse,
    fallback_rect: Rect,
    tab_titles: &[&str],
    active_tab: usize,
    is_dirty: bool,
) -> Vec<SettingsSemanticItem> {
    let mut out =
        Vec::with_capacity(1 + response.tab_rects.len() + response.footer_button_rects.len());
    out.push(SettingsSemanticItem {
        id: "settings-dialog".to_owned(),
        role: "dialog",
        label: dialog_label.to_owned(),
        rect: response.dialog_rect.unwrap_or(fallback_rect),
        enabled: true,
        selected: false,
        value: tab_titles.get(active_tab).map(|s| (*s).to_owned()),
    });
    for (idx, rect) in response.tab_rects.iter().enumerate() {
        out.push(SettingsSemanticItem {
            id: format!("settings-tab-{idx}"),
            role: "tab",
            label: tab_titles
                .get(idx)
                .copied()
                .unwrap_or("Settings Tab")
                .to_owned(),
            rect: *rect,
            enabled: true,
            selected: idx == active_tab,
            value: None,
        });
    }
    for &(act, rect) in &response.footer_button_rects {
        let (id, label, enabled) = match act {
            DialogAction::RestoreDefault => {
                ("settings-btn-restore-default", "Restore Default", true)
            }
            DialogAction::Ok => ("settings-btn-ok", "OK", true),
            DialogAction::Cancel => ("settings-btn-cancel", "Cancel", true),
            DialogAction::Apply => ("settings-btn-apply", "Apply", is_dirty),
            DialogAction::Extra(_) => continue,
        };
        out.push(SettingsSemanticItem {
            id: id.to_owned(),
            role: "button",
            label: label.to_owned(),
            rect,
            enabled,
            selected: false,
            value: None,
        });
    }
    out
}
