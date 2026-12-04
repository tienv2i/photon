//! Session UI preferences & persisted `ui_state.json` adapter for `photon-image-editor`.
//!
//! Independently persisted from `config.json`: when `config.workspace.remember_ui_state`
//! is `true`, window size and panel dock/floating geometry are saved atomically on exit.

use std::path::Path;

use comp_egui_kit::{
    AntiAliasingMode, FONT_SCALE_PCT_MAX, FONT_SCALE_PCT_MIN, FontChoice, SidebarDockState,
    TabbedSidebarDockState, ThemeMode, UI_SCALE_PCT_MAX, UI_SCALE_PCT_MIN,
};
use editor_protocol::{ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode, EditorConfig};
use fw_storage::{load_json_or_recover, write_json_atomically};
use serde::{Deserialize, Serialize};

/// Built-in panel ids hosted by the Editor right dock (dynamic plugin panels use `plugin:<plugin_id>:<panel_id>`).
pub const RIGHT_DOCK_PANEL_IDS: [&str; 7] = [
    "tool_options",
    "properties",
    "align",
    "color",
    "adjustments",
    "history",
    "layers",
];

fn default_right_dock_groups() -> TabbedSidebarDockState {
    TabbedSidebarDockState::new(&[
        &["tool_options", "properties", "history"],
        &["layers", "align"],
    ])
}

#[derive(Debug, Clone)]
pub struct EditorUiPrefs {
    pub theme_mode: ThemeMode,
    pub ui_scale_pct: u16,
    pub font_scale_pct: u16,
    pub font_choice: FontChoice,
    pub custom_font_path: String,
    pub use_svg_icons: bool,
    pub hardware_acceleration: bool,
    pub anti_aliasing: AntiAliasingMode,
    pub show_layers_panel: bool,
    pub show_history_panel: bool,
    /// Active tab inside the right utility panel: `0` = Tool Options, `1` = History.
    pub active_utility_tab: usize,
    pub right_dock: SidebarDockState,
    pub right_dock_groups: TabbedSidebarDockState,
    pub show_settings_dialog: bool,
    pub settings_tab: usize,
    /// Tool rail uses 2 columns (76pt) instead of 1 (48pt).
    pub tool_rail_two_columns: bool,
}

impl Default for EditorUiPrefs {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            ui_scale_pct: 100,
            font_scale_pct: 100,
            font_choice: FontChoice::BuiltinNoto,
            custom_font_path: String::new(),
            use_svg_icons: false,
            hardware_acceleration: true,
            anti_aliasing: AntiAliasingMode::Smooth,
            show_layers_panel: true,
            show_history_panel: true,
            active_utility_tab: 0,
            right_dock: SidebarDockState::new(&["layers", "history"]),
            right_dock_groups: default_right_dock_groups(),
            show_settings_dialog: false,
            settings_tab: 0,
            tool_rail_two_columns: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPersistedUiState {
    pub window_width: u16,
    pub window_height: u16,
    #[serde(default)]
    pub window_maximized: bool,
    pub right_sidebar_width: u16,
    pub show_layers_panel: bool,
    pub show_history_panel: bool,
    pub active_utility_tab: usize,
    pub right_dock: SidebarDockState,
    #[serde(default)]
    pub right_dock_groups: TabbedSidebarDockState,
    pub tool_rail_two_columns: bool,
}

impl Default for EditorPersistedUiState {
    fn default() -> Self {
        Self {
            window_width: 1360,
            window_height: 860,
            window_maximized: false,
            right_sidebar_width: 288,
            show_layers_panel: true,
            show_history_panel: true,
            active_utility_tab: 0,
            right_dock: SidebarDockState::new(&["layers", "history"]),
            right_dock_groups: default_right_dock_groups(),
            tool_rail_two_columns: false,
        }
    }
}

pub fn load_editor_ui_state(path: &Path) -> Option<EditorPersistedUiState> {
    if !path.is_file() {
        return None;
    }
    let (loaded, _) = load_json_or_recover(
        path,
        "editor_ui_state",
        |s: EditorPersistedUiState| (s, false),
        EditorPersistedUiState::default,
    );
    Some(loaded)
}

pub fn save_editor_ui_state(state: &EditorPersistedUiState, path: &Path) -> std::io::Result<()> {
    write_json_atomically(state, path)
}

impl EditorUiPrefs {
    pub fn reset_layout(&mut self) {
        self.show_layers_panel = true;
        self.show_history_panel = true;
        self.tool_rail_two_columns = false;
        self.right_dock = SidebarDockState::new(&["layers", "history"]);
        self.right_dock_groups = default_right_dock_groups();
        self.show_layers_panel = true;
        self.show_history_panel = true;
        self.active_utility_tab = 0;
    }

    pub fn is_panel_open(&self, id: &str) -> bool {
        self.right_dock_groups.is_open(id)
    }

    pub fn set_panel_open(&mut self, id: &str, open: bool) {
        if open {
            self.right_dock_groups.open_tab(id, Some("grp_0"));
        } else {
            self.right_dock_groups.close_tab(id);
        }
        self.sync_legacy_panel_flags();
    }

    pub fn focus_panel(&mut self, id: &str) {
        self.right_dock_groups.open_tab(id, Some("grp_0"));
        self.sync_legacy_panel_flags();
    }

    pub fn sync_legacy_panel_flags(&mut self) {
        self.show_layers_panel = self.right_dock_groups.is_open("layers");
        self.show_history_panel = self.right_dock_groups.is_open("history");
        if let Some(gi) = self.right_dock_groups.group_of("tool_options") {
            self.active_utility_tab = self.right_dock_groups.groups[gi]
                .tabs
                .iter()
                .position(|t| t == "tool_options")
                .unwrap_or(0);
        }
    }

    fn migrate_right_dock_groups(saved: &EditorPersistedUiState) -> TabbedSidebarDockState {
        if !saved.right_dock_groups.groups.is_empty() {
            return saved.right_dock_groups.clone();
        }
        let order = saved.right_dock.order_snapshot();
        let has_history = order.iter().any(|id| id == "history") || saved.show_history_panel;
        let has_layers = order.iter().any(|id| id == "layers") || saved.show_layers_panel;
        let mut utility = vec!["tool_options", "properties"];
        if has_history {
            utility.push("history");
        }
        let mut state = TabbedSidebarDockState::new(&[&["tool_options", "properties"][..]]);
        state.groups[0].tabs = utility.into_iter().map(str::to_owned).collect();
        state.groups[0].active_tab = saved.active_utility_tab.min(state.groups[0].tabs.len() - 1);
        if has_layers {
            state.groups.push(comp_egui_kit::sidebar::DockTabGroup {
                id: "grp_1".to_owned(),
                tabs: vec!["layers".to_owned()],
                active_tab: 0,
            });
        }
        state
    }

    pub fn from_config(cfg: &EditorConfig) -> Self {
        Self {
            theme_mode: match cfg.appearance.theme {
                ConfigThemeMode::Dark => ThemeMode::Dark,
                ConfigThemeMode::Light => ThemeMode::Light,
                ConfigThemeMode::System => ThemeMode::System,
            },
            ui_scale_pct: cfg
                .appearance
                .ui_scale_pct
                .clamp(UI_SCALE_PCT_MIN, UI_SCALE_PCT_MAX),
            font_scale_pct: cfg
                .appearance
                .font_scale_pct
                .clamp(FONT_SCALE_PCT_MIN, FONT_SCALE_PCT_MAX),
            font_choice: match cfg.appearance.font_choice {
                ConfigFontChoice::BuiltinNoto => FontChoice::BuiltinNoto,
                ConfigFontChoice::SystemUi => FontChoice::SystemUi,
                ConfigFontChoice::BuiltinSans => FontChoice::BuiltinSans,
                ConfigFontChoice::Cantarell => FontChoice::Cantarell,
                ConfigFontChoice::NotoSans => FontChoice::NotoSans,
                ConfigFontChoice::SegoeUi => FontChoice::SegoeUi,
                ConfigFontChoice::DejaVuSans => FontChoice::DejaVuSans,
                ConfigFontChoice::Monospace => FontChoice::Monospace,
                ConfigFontChoice::CustomFile => FontChoice::CustomFile,
            },
            custom_font_path: cfg.appearance.custom_font_path.clone().unwrap_or_default(),
            use_svg_icons: cfg.appearance.use_svg_icons,
            hardware_acceleration: cfg.appearance.hardware_acceleration,
            anti_aliasing: match cfg.appearance.anti_aliasing {
                ConfigAntiAliasingMode::Off => AntiAliasingMode::Off,
                ConfigAntiAliasingMode::Smooth => AntiAliasingMode::Smooth,
                ConfigAntiAliasingMode::HighQuality => AntiAliasingMode::HighQuality,
            },
            ..Self::default()
        }
    }

    pub fn apply_ui_state(&mut self, saved: &EditorPersistedUiState) {
        self.show_layers_panel = saved.show_layers_panel;
        self.show_history_panel = saved.show_history_panel;
        self.active_utility_tab = saved.active_utility_tab;
        self.tool_rail_two_columns = saved.tool_rail_two_columns;
        self.right_dock = saved.right_dock.clone();
        self.right_dock_groups = Self::migrate_right_dock_groups(saved);
        self.right_dock_groups.sanitize();
        self.sync_legacy_panel_flags();
        // The right dock always starts docked and full-height. Floating stays available as an
        // explicit per-panel header action, but a stale floating layout from an earlier session
        // must never resurface as a surprise window.
        for id in RIGHT_DOCK_PANEL_IDS {
            self.right_dock.set_floating(id, false);
        }
        let group_ids: Vec<String> = self
            .right_dock_groups
            .groups
            .iter()
            .map(|g| g.id.clone())
            .collect();
        for id in group_ids {
            self.right_dock_groups.set_floating(&id, false);
        }
    }

    pub fn to_persisted_ui_state(
        &self,
        cfg: &EditorConfig,
        window_width: u16,
        window_height: u16,
        window_maximized: bool,
    ) -> EditorPersistedUiState {
        EditorPersistedUiState {
            window_width: window_width.clamp(720, 4096),
            window_height: window_height.clamp(480, 4096),
            window_maximized,
            right_sidebar_width: cfg.workspace.right_sidebar_width.clamp(220, 560),
            show_layers_panel: self.show_layers_panel,
            show_history_panel: self.show_history_panel,
            active_utility_tab: self.active_utility_tab,
            right_dock: self.right_dock.clone(),
            right_dock_groups: self.right_dock_groups.clone(),
            tool_rail_two_columns: self.tool_rail_two_columns,
        }
    }

    pub fn sync_to_config(&self, cfg: &mut EditorConfig) {
        cfg.appearance.theme = match self.theme_mode {
            ThemeMode::Dark => ConfigThemeMode::Dark,
            ThemeMode::Light => ConfigThemeMode::Light,
            ThemeMode::System => ConfigThemeMode::System,
        };
        cfg.appearance.ui_scale_pct = self.ui_scale_pct.clamp(UI_SCALE_PCT_MIN, UI_SCALE_PCT_MAX);
        cfg.appearance.font_scale_pct = self
            .font_scale_pct
            .clamp(FONT_SCALE_PCT_MIN, FONT_SCALE_PCT_MAX);
        cfg.appearance.font_choice = match self.font_choice {
            FontChoice::BuiltinNoto => ConfigFontChoice::BuiltinNoto,
            FontChoice::SystemUi => ConfigFontChoice::SystemUi,
            FontChoice::BuiltinSans => ConfigFontChoice::BuiltinSans,
            FontChoice::Cantarell => ConfigFontChoice::Cantarell,
            FontChoice::NotoSans => ConfigFontChoice::NotoSans,
            FontChoice::SegoeUi => ConfigFontChoice::SegoeUi,
            FontChoice::DejaVuSans => ConfigFontChoice::DejaVuSans,
            FontChoice::Monospace => ConfigFontChoice::Monospace,
            FontChoice::CustomFile => ConfigFontChoice::CustomFile,
        };
        cfg.appearance.custom_font_path = if self.custom_font_path.trim().is_empty() {
            None
        } else {
            Some(self.custom_font_path.trim().to_owned())
        };
        cfg.appearance.use_svg_icons = self.use_svg_icons;
        cfg.appearance.hardware_acceleration = self.hardware_acceleration;
        cfg.appearance.anti_aliasing = match self.anti_aliasing {
            AntiAliasingMode::Off => ConfigAntiAliasingMode::Off,
            AntiAliasingMode::Smooth => ConfigAntiAliasingMode::Smooth,
            AntiAliasingMode::HighQuality => ConfigAntiAliasingMode::HighQuality,
        };
    }

    pub fn common_prefs(&self) -> comp_egui_kit::CommonUiPrefs {
        comp_egui_kit::CommonUiPrefs {
            theme_mode: self.theme_mode,
            ui_scale_pct: self.ui_scale_pct,
            font_scale_pct: self.font_scale_pct,
            font_choice: self.font_choice,
            custom_font_path: self.custom_font_path.clone(),
            custom_mono_font_path: String::new(),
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
        self.custom_font_path = common.custom_font_path.clone();
        self.use_svg_icons = common.use_svg_icons;
        self.hardware_acceleration = common.hardware_acceleration;
        self.anti_aliasing = common.anti_aliasing;
    }

    pub fn font_policy(&self) -> comp_egui_kit::FontSourcePolicy {
        self.common_prefs().font_policy()
    }
}
