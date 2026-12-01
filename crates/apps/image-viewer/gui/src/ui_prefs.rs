//! Runtime GUI presentation state bridging durable per-app `ViewerConfig` (`config.json`)
//! and per-instance `ViewerUiState` (`ui_state.json`).

use std::collections::BTreeMap;
use std::path::Path;

use comp_egui_kit::{
    AntiAliasingMode, FONT_SCALE_PCT_MAX, FONT_SCALE_PCT_MIN, FontChoice, FontSourcePolicy,
    ThemeMode, UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN,
};
use viewer_host::{load_viewer_ui_state, save_viewer_config, save_viewer_ui_state};
use viewer_protocol::{
    AppearanceConfig, ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode, RegionOcrConfig,
    ToolbarConfig, ToolbarIconSize, ViewerConfig, ViewerUiState, ViewportBackground,
};

#[derive(Debug, Clone, PartialEq)]
pub struct ViewerUiPrefs {
    pub theme_mode: ThemeMode,
    pub ui_scale_pct: u16,
    pub font_scale_pct: u16,
    pub font_choice: FontChoice,
    pub custom_font_path: Option<String>,
    pub custom_mono_font_path: Option<String>,
    pub viewport_bg: ViewportBackground,
    pub viewport_custom_rgb: [u8; 3],
    pub use_svg_icons: bool,
    /// Toolbar button size in points (durable `appearance.toolbar_icon_size`).
    pub toolbar_icon_size: ToolbarIconSize,
    /// Toolbar placement & HUD options (`appearance.toolbar`).
    pub toolbar: ToolbarConfig,
    pub hardware_acceleration: bool,
    pub anti_aliasing: AntiAliasingMode,
    pub window_width: u32,
    pub window_height: u32,
    pub window_maximized: bool,
    pub show_info: bool,
    pub show_inspector: bool,
    pub show_filmstrip: bool,
    pub show_color_panel: bool,
    /// OCR & Translate sidebar visibility (session-scoped like the Color panel).
    pub show_region_panel: bool,
    /// Quick Edit sidebar visibility (session-scoped like the Color panel).
    pub show_quick_edit_panel: bool,
    /// Staged OCR language/live-policy edits from the Tool Options card.
    pub region: RegionOcrConfig,
    pub sidebar_order: Vec<String>,
    pub sidebar_collapsed: Vec<String>,
    pub sidebar_floating: Option<Vec<String>>,
    pub sidebar_floating_rects: BTreeMap<String, [f32; 4]>,
    pub tile_height_pt: u16,
    pub show_settings_dialog: bool,
    pub settings_tab: usize,
    pub last_monitor_w_pt: Option<u32>,
    pub last_monitor_h_pt: Option<u32>,
    pub last_native_ppp_milli: Option<u32>,
}

impl Default for ViewerUiPrefs {
    fn default() -> Self {
        Self::from_config_and_state(&ViewerConfig::default(), &ViewerUiState::default())
    }
}

impl ViewerUiPrefs {
    pub fn from_config_and_state(cfg: &ViewerConfig, ui_state: &ViewerUiState) -> Self {
        Self {
            theme_mode: to_kit_theme(cfg.appearance.theme_mode),
            ui_scale_pct: cfg
                .appearance
                .ui_scale_pct
                .clamp(UI_SCALE_PCT_MIN, UI_SCALE_PCT_MAX),
            font_scale_pct: cfg
                .appearance
                .font_scale_pct
                .clamp(FONT_SCALE_PCT_MIN, FONT_SCALE_PCT_MAX),
            font_choice: to_kit_font(cfg.appearance.font_choice),
            custom_font_path: cfg.appearance.custom_font_path.clone(),
            custom_mono_font_path: cfg.appearance.custom_mono_font_path.clone(),
            viewport_bg: cfg.appearance.viewport_bg,
            viewport_custom_rgb: cfg.appearance.viewport_custom_rgb,
            use_svg_icons: cfg.appearance.use_svg_icons,
            toolbar_icon_size: cfg.appearance.toolbar_icon_size,
            toolbar: cfg.appearance.toolbar.sanitized(),
            hardware_acceleration: cfg.appearance.hardware_acceleration,
            anti_aliasing: to_kit_aa(cfg.appearance.anti_aliasing),
            window_width: ui_state.window_width.clamp(380, 7680),
            window_height: ui_state.window_height.clamp(300, 4320),
            window_maximized: ui_state.window_maximized,
            show_info: cfg.window.remember_ui_state && ui_state.show_info,
            show_inspector: if cfg.window.remember_ui_state {
                ui_state.show_inspector
            } else {
                false
            },
            show_filmstrip: if cfg.window.remember_ui_state {
                ui_state.show_filmstrip
            } else {
                cfg.filmstrip.default_visible
            },
            show_color_panel: if cfg.window.remember_ui_state {
                ui_state.show_color_panel
            } else {
                false
            },
            show_region_panel: if cfg.window.remember_ui_state {
                ui_state.show_region_panel
            } else {
                false
            },
            show_quick_edit_panel: if cfg.window.remember_ui_state {
                ui_state.show_quick_edit_panel
            } else {
                false
            },
            region: cfg.region.clone().sanitized(),
            sidebar_order: if cfg.window.remember_ui_state {
                ui_state.sidebar_order.clone()
            } else {
                Vec::new()
            },
            sidebar_collapsed: if cfg.window.remember_ui_state {
                ui_state.sidebar_collapsed.clone()
            } else {
                Vec::new()
            },
            sidebar_floating: if cfg.window.remember_ui_state {
                ui_state.sidebar_floating.clone()
            } else {
                None
            },
            sidebar_floating_rects: if cfg.window.remember_ui_state {
                ui_state.sidebar_floating_rects.clone()
            } else {
                BTreeMap::new()
            },
            tile_height_pt: cfg.filmstrip.tile_height_pt.clamp(64, 180),
            show_settings_dialog: false,
            settings_tab: 0,
            last_monitor_w_pt: ui_state.last_monitor_w_pt,
            last_monitor_h_pt: ui_state.last_monitor_h_pt,
            last_native_ppp_milli: ui_state.last_native_ppp_milli,
        }
    }

    pub fn font_policy(&self) -> FontSourcePolicy {
        self.common_prefs().font_policy()
    }

    pub fn common_prefs(&self) -> comp_egui_kit::CommonUiPrefs {
        comp_egui_kit::CommonUiPrefs {
            theme_mode: self.theme_mode,
            ui_scale_pct: self.ui_scale_pct,
            font_scale_pct: self.font_scale_pct,
            font_choice: self.font_choice,
            custom_font_path: self.custom_font_path.clone().unwrap_or_default(),
            custom_mono_font_path: self.custom_mono_font_path.clone().unwrap_or_default(),
            use_svg_icons: self.use_svg_icons,
            hardware_acceleration: self.hardware_acceleration,
            anti_aliasing: self.anti_aliasing,
        }
    }

    pub fn apply_common_prefs(&mut self, common: &comp_egui_kit::CommonUiPrefs) {
        self.theme_mode = common.theme_mode;
        self.ui_scale_pct = common.ui_scale_pct;
        self.font_scale_pct = common.font_scale_pct;
        self.font_choice = common.font_choice;
        self.custom_font_path = (!common.custom_font_path.trim().is_empty())
            .then(|| common.custom_font_path.trim().to_owned());
        self.custom_mono_font_path = (!common.custom_mono_font_path.trim().is_empty())
            .then(|| common.custom_mono_font_path.trim().to_owned());
        self.use_svg_icons = common.use_svg_icons;
        self.hardware_acceleration = common.hardware_acceleration;
        self.anti_aliasing = common.anti_aliasing;
    }

    pub fn load(ui_state_path: &Path, cfg: &ViewerConfig) -> Self {
        let ui_state = load_viewer_ui_state(ui_state_path, cfg);
        Self::from_config_and_state(cfg, &ui_state)
    }

    pub fn save_ui_state(&self, ui_state_path: &Path, remember_ui_state: bool) {
        let state = if remember_ui_state {
            ViewerUiState {
                window_width: self.window_width,
                window_height: self.window_height,
                window_maximized: self.window_maximized,
                show_info: self.show_info,
                show_inspector: self.show_inspector,
                show_filmstrip: self.show_filmstrip,
                show_color_panel: self.show_color_panel,
                show_region_panel: self.show_region_panel,
                show_quick_edit_panel: self.show_quick_edit_panel,
                sidebar_order: self.sidebar_order.clone(),
                sidebar_collapsed: self.sidebar_collapsed.clone(),
                sidebar_floating: self.sidebar_floating.clone(),
                sidebar_floating_rects: self.sidebar_floating_rects.clone(),
                last_monitor_w_pt: self.last_monitor_w_pt,
                last_monitor_h_pt: self.last_monitor_h_pt,
                last_native_ppp_milli: self.last_native_ppp_milli,
            }
        } else {
            ViewerUiState {
                window_width: self.window_width,
                window_height: self.window_height,
                window_maximized: self.window_maximized,
                show_info: false,
                show_inspector: false,
                show_filmstrip: false,
                show_color_panel: false,
                show_region_panel: false,
                show_quick_edit_panel: false,
                sidebar_order: Vec::new(),
                sidebar_collapsed: Vec::new(),
                sidebar_floating: None,
                sidebar_floating_rects: BTreeMap::new(),
                last_monitor_w_pt: self.last_monitor_w_pt,
                last_monitor_h_pt: self.last_monitor_h_pt,
                last_native_ppp_milli: self.last_native_ppp_milli,
            }
        };
        save_viewer_ui_state(&state, ui_state_path);
    }

    pub fn resolved_viewport_bg(&self, theme_canvas: egui::Color32) -> egui::Color32 {
        match self.viewport_bg.resolve_rgb(self.viewport_custom_rgb) {
            Some([r, g, b]) => egui::Color32::from_rgb(r, g, b),
            None => theme_canvas,
        }
    }

    /// Write all appearance + toolbar settings onto `cfg.appearance` in one shared place so
    /// Settings normalization and config saves never drift.
    pub fn apply_appearance_to(&self, appearance: &mut AppearanceConfig) {
        *appearance = AppearanceConfig {
            theme_mode: from_kit_theme(self.theme_mode),
            ui_scale_pct: self.ui_scale_pct.clamp(UI_SCALE_PCT_MIN, UI_SCALE_PCT_MAX),
            font_scale_pct: self
                .font_scale_pct
                .clamp(FONT_SCALE_PCT_MIN, FONT_SCALE_PCT_MAX),
            font_choice: from_kit_font(self.font_choice),
            custom_font_path: self.custom_font_path.clone(),
            custom_mono_font_path: self.custom_mono_font_path.clone(),
            viewport_bg: self.viewport_bg,
            viewport_custom_rgb: self.viewport_custom_rgb,
            use_svg_icons: self.use_svg_icons,
            toolbar_icon_size: self.toolbar_icon_size,
            toolbar: self.toolbar.sanitized(),
            hardware_acceleration: self.hardware_acceleration,
            anti_aliasing: from_kit_aa(self.anti_aliasing),
        };
    }

    pub fn sync_into_config_and_save(&self, cfg: &mut ViewerConfig, config_path: &Path) {
        self.apply_appearance_to(&mut cfg.appearance);
        // OCR & Translate options live in `config.region`; only overlay toggles + languages are
        // staged in prefs so startup discovery stays untouched.
        cfg.region = self.region.clone().sanitized();
        let _ = save_viewer_config(cfg, config_path);
    }
}

fn to_kit_aa(a: ConfigAntiAliasingMode) -> AntiAliasingMode {
    match a {
        ConfigAntiAliasingMode::Off => AntiAliasingMode::Off,
        ConfigAntiAliasingMode::Smooth => AntiAliasingMode::Smooth,
        ConfigAntiAliasingMode::HighQuality => AntiAliasingMode::HighQuality,
    }
}

fn from_kit_aa(a: AntiAliasingMode) -> ConfigAntiAliasingMode {
    match a {
        AntiAliasingMode::Off => ConfigAntiAliasingMode::Off,
        AntiAliasingMode::Smooth => ConfigAntiAliasingMode::Smooth,
        AntiAliasingMode::HighQuality => ConfigAntiAliasingMode::HighQuality,
    }
}

fn to_kit_theme(m: ConfigThemeMode) -> ThemeMode {
    match m {
        ConfigThemeMode::Dark => ThemeMode::Dark,
        ConfigThemeMode::Light => ThemeMode::Light,
        ConfigThemeMode::System => ThemeMode::System,
    }
}

fn from_kit_theme(m: ThemeMode) -> ConfigThemeMode {
    match m {
        ThemeMode::Dark => ConfigThemeMode::Dark,
        ThemeMode::Light => ConfigThemeMode::Light,
        ThemeMode::System => ConfigThemeMode::System,
    }
}

fn to_kit_font(f: ConfigFontChoice) -> FontChoice {
    match f {
        ConfigFontChoice::BuiltinNoto => FontChoice::BuiltinNoto,
        ConfigFontChoice::SystemUi => FontChoice::SystemUi,
        ConfigFontChoice::BuiltinSans => FontChoice::BuiltinSans,
        ConfigFontChoice::Cantarell => FontChoice::Cantarell,
        ConfigFontChoice::NotoSans => FontChoice::NotoSans,
        ConfigFontChoice::SegoeUi => FontChoice::SegoeUi,
        ConfigFontChoice::DejaVuSans => FontChoice::DejaVuSans,
        ConfigFontChoice::Monospace => FontChoice::Monospace,
        ConfigFontChoice::CustomFile => FontChoice::CustomFile,
    }
}

fn from_kit_font(f: FontChoice) -> ConfigFontChoice {
    match f {
        FontChoice::BuiltinNoto => ConfigFontChoice::BuiltinNoto,
        FontChoice::SystemUi => ConfigFontChoice::SystemUi,
        FontChoice::BuiltinSans => ConfigFontChoice::BuiltinSans,
        FontChoice::Cantarell => ConfigFontChoice::Cantarell,
        FontChoice::NotoSans => ConfigFontChoice::NotoSans,
        FontChoice::SegoeUi => ConfigFontChoice::SegoeUi,
        FontChoice::DejaVuSans => ConfigFontChoice::DejaVuSans,
        FontChoice::Monospace => ConfigFontChoice::Monospace,
        FontChoice::CustomFile => ConfigFontChoice::CustomFile,
    }
}
