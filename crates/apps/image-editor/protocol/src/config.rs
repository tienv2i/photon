//! Independent per-app persistent `config.json` schema for `photon-image-editor`
//! (`~/.config/photon-image-editor[-dev]/config.json`), cleanly isolated from Viewer/Manager
//! and separate from session-only GUI panel geometry (`ui_state.json`).

use fw_protocol::{CompanionAppSpec, QuickSlotKind, sanitize_quick_actions};
pub use fw_protocol::{
    ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode, StartupWindowMode,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const EDITOR_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBackgroundMode {
    #[default]
    DarkNeutral,
    Charcoal,
    LightNeutral,
    Custom,
}

impl CanvasBackgroundMode {
    pub const ALL: [Self; 4] = [
        Self::DarkNeutral,
        Self::Charcoal,
        Self::LightNeutral,
        Self::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DarkNeutral => "Dark Neutral (#1E1E1E)",
            Self::Charcoal => "Charcoal (#282828)",
            Self::LightNeutral => "Light Neutral (#D8D8D8)",
            Self::Custom => "Custom…",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridStyle {
    #[default]
    Lines,
    Dashed,
    Dots,
}

impl GridStyle {
    pub const ALL: [Self; 3] = [Self::Lines, Self::Dashed, Self::Dots];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lines => "Lines",
            Self::Dashed => "Dashed",
            Self::Dots => "Dots",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_grid_subdivisions() -> u8 {
    4
}

fn default_grid_color() -> String {
    "#78A0DC".to_owned()
}

fn default_grid_opacity_pct() -> u8 {
    35
}

fn default_snap_tolerance_pt() -> u8 {
    8
}

fn default_canvas_bg_custom() -> String {
    "#202024".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ConfigThemeMode,
    pub ui_scale_pct: u16,
    pub font_scale_pct: u16,
    pub font_choice: ConfigFontChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_font_path: Option<String>,
    #[serde(default)]
    pub use_svg_icons: bool,
    #[serde(default = "default_true")]
    pub hardware_acceleration: bool,
    #[serde(default)]
    pub anti_aliasing: ConfigAntiAliasingMode,
    #[serde(default)]
    pub canvas_bg_mode: CanvasBackgroundMode,
    #[serde(default = "default_canvas_bg_custom")]
    pub canvas_bg_custom: String,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ConfigThemeMode::Dark,
            ui_scale_pct: 100,
            font_scale_pct: 100,
            font_choice: ConfigFontChoice::BuiltinNoto,
            custom_font_path: None,
            use_svg_icons: false,
            hardware_acceleration: true,
            anti_aliasing: ConfigAntiAliasingMode::Smooth,
            canvas_bg_mode: CanvasBackgroundMode::DarkNeutral,
            canvas_bg_custom: default_canvas_bg_custom(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditorQuickActionId {
    Separator,
    Spring,
    NewDocument,
    OpenFile,
    Save,
    Export,
    Undo,
    Redo,
    ResetDocument,
    AddLayer,
    ZoomOut,
    ZoomIn,
    FitView,
    ActualSize,
    ToggleRulers,
    ToggleGuides,
    ToggleGrid,
    ToggleSnap,
    QuickColor,
}

impl EditorQuickActionId {
    pub const ALL: [Self; 19] = [
        Self::Separator,
        Self::Spring,
        Self::NewDocument,
        Self::OpenFile,
        Self::Save,
        Self::Export,
        Self::Undo,
        Self::Redo,
        Self::ResetDocument,
        Self::AddLayer,
        Self::ZoomOut,
        Self::ZoomIn,
        Self::FitView,
        Self::ActualSize,
        Self::ToggleRulers,
        Self::ToggleGuides,
        Self::ToggleGrid,
        Self::ToggleSnap,
        Self::QuickColor,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Separator => "--- Separator ---",
            Self::Spring => "--- Flexible Spring ---",
            Self::NewDocument => "New Document (Ctrl+N)",
            Self::OpenFile => "Open File (Ctrl+O)",
            Self::Save => "Save (Ctrl+S)",
            Self::Export => "Export (Ctrl+Shift+E)",
            Self::Undo => "Undo (Ctrl+Z)",
            Self::Redo => "Redo (Ctrl+Shift+Z)",
            Self::ResetDocument => "Reset to Original",
            Self::AddLayer => "New Layer (Ctrl+Shift+N)",
            Self::ZoomOut => "Zoom Out (-)",
            Self::ZoomIn => "Zoom In (+)",
            Self::FitView => "Fit to View (0)",
            Self::ActualSize => "Actual Size 1:1 (1)",
            Self::ToggleRulers => "Toggle Rulers (Ctrl+R)",
            Self::ToggleGuides => "Toggle Guides (Ctrl+;)",
            Self::ToggleGrid => "Toggle Grid (Ctrl+')",
            Self::ToggleSnap => "Toggle Snap (Ctrl+Shift+;)",
            Self::QuickColor => "Quick Color Picker",
        }
    }

    /// Plain action name without the shortcut suffix, for space-constrained lists such as the
    /// Quick Actions organizer where `label()` would be truncated mid-shortcut.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Separator => "Separator",
            Self::Spring => "Spring",
            Self::NewDocument => "New Document",
            Self::OpenFile => "Open File",
            Self::Save => "Save",
            Self::Export => "Export",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::ResetDocument => "Reset",
            Self::AddLayer => "New Layer",
            Self::ZoomOut => "Zoom Out",
            Self::ZoomIn => "Zoom In",
            Self::FitView => "Fit to View",
            Self::ActualSize => "Actual Size 1:1",
            Self::ToggleRulers => "Toggle Rulers",
            Self::ToggleGuides => "Toggle Guides",
            Self::ToggleGrid => "Toggle Grid",
            Self::ToggleSnap => "Toggle Snap",
            Self::QuickColor => "Quick Color",
        }
    }
}

fn default_editor_quick_order() -> Vec<EditorQuickActionId> {
    vec![
        EditorQuickActionId::NewDocument,
        EditorQuickActionId::OpenFile,
        EditorQuickActionId::Save,
        EditorQuickActionId::Separator,
        EditorQuickActionId::Undo,
        EditorQuickActionId::Redo,
        EditorQuickActionId::ResetDocument,
        EditorQuickActionId::Separator,
        EditorQuickActionId::AddLayer,
        EditorQuickActionId::FitView,
        EditorQuickActionId::ActualSize,
        EditorQuickActionId::ToggleRulers,
        EditorQuickActionId::ToggleGrid,
        EditorQuickActionId::ToggleSnap,
        EditorQuickActionId::QuickColor,
    ]
}

fn default_editor_quick_pinned() -> Vec<EditorQuickActionId> {
    vec![
        EditorQuickActionId::NewDocument,
        EditorQuickActionId::OpenFile,
        EditorQuickActionId::Save,
        EditorQuickActionId::Undo,
        EditorQuickActionId::Redo,
        EditorQuickActionId::ResetDocument,
        EditorQuickActionId::ToggleSnap,
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EditorQuickActionConfig {
    #[serde(default = "default_editor_quick_order")]
    pub active: Vec<EditorQuickActionId>,
    #[serde(default = "default_editor_quick_pinned")]
    pub pinned: Vec<EditorQuickActionId>,
}

impl Default for EditorQuickActionConfig {
    fn default() -> Self {
        Self {
            active: default_editor_quick_order(),
            pinned: default_editor_quick_pinned(),
        }
    }
}

impl EditorQuickActionConfig {
    pub fn sanitized(mut self) -> Self {
        let (mut active, mut pinned) =
            sanitize_quick_actions(self.active, self.pinned, |id| match id {
                EditorQuickActionId::Spring => QuickSlotKind::Spring,
                EditorQuickActionId::Separator => QuickSlotKind::Separator,
                _ => QuickSlotKind::Action,
            });
        if active.is_empty() {
            active = default_editor_quick_order();
        }
        pinned.retain(|p| active.contains(p));
        self.active = active;
        self.pinned = pinned;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EditorWorkspaceConfig {
    pub default_doc_width: u32,
    pub default_doc_height: u32,
    pub show_rulers: bool,
    pub show_guides: bool,
    #[serde(default)]
    pub guides_locked: bool,
    pub show_grid: bool,
    pub grid_spacing_px: u32,
    #[serde(default = "default_grid_subdivisions")]
    pub grid_subdivisions: u8,
    #[serde(default)]
    pub grid_style: GridStyle,
    #[serde(default = "default_grid_color")]
    pub grid_color: String,
    #[serde(default = "default_grid_opacity_pct")]
    pub grid_opacity_pct: u8,
    #[serde(default = "default_true")]
    pub snap_enabled: bool,
    #[serde(default = "default_true")]
    pub snap_to_grid: bool,
    #[serde(default = "default_true")]
    pub snap_to_guides: bool,
    #[serde(default = "default_true")]
    pub snap_to_canvas: bool,
    #[serde(default = "default_true")]
    pub snap_to_layers: bool,
    #[serde(default = "default_snap_tolerance_pt")]
    pub snap_tolerance_pt: u8,
    #[serde(default)]
    pub startup_sizing: StartupWindowMode,
    pub remember_ui_state: bool,
    #[serde(default = "default_true")]
    pub backup_on_save: bool,
    pub min_width_pt: u16,
    pub min_height_pt: u16,
    pub right_sidebar_width: u16,
}

impl Default for EditorWorkspaceConfig {
    fn default() -> Self {
        Self {
            default_doc_width: 1920,
            default_doc_height: 1080,
            show_rulers: true,
            show_guides: true,
            guides_locked: false,
            show_grid: false,
            grid_spacing_px: 32,
            grid_subdivisions: default_grid_subdivisions(),
            grid_style: GridStyle::Lines,
            grid_color: default_grid_color(),
            grid_opacity_pct: default_grid_opacity_pct(),
            snap_enabled: true,
            snap_to_grid: true,
            snap_to_guides: true,
            snap_to_canvas: true,
            snap_to_layers: true,
            snap_tolerance_pt: default_snap_tolerance_pt(),
            startup_sizing: StartupWindowMode::LastState,
            remember_ui_state: true,
            backup_on_save: true,
            min_width_pt: 960,
            min_height_pt: 620,
            right_sidebar_width: 288,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EditorPerformanceConfig {
    pub undo_budget_mib: u32,
    pub undo_max_steps: u32,
    pub cpu_tile_cache_mib: u32,
    pub gpu_tile_budget_mib: u32,
    pub thumb_cache_mib: u32,
}

impl Default for EditorPerformanceConfig {
    fn default() -> Self {
        Self {
            undo_budget_mib: 256,
            undo_max_steps: 64,
            cpu_tile_cache_mib: 128,
            gpu_tile_budget_mib: 96,
            thumb_cache_mib: 16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EditorCompanionAppsConfig {
    pub viewer: CompanionAppSpec,
    pub manager: CompanionAppSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EditorConfig {
    pub version: u32,
    pub appearance: AppearanceConfig,
    pub workspace: EditorWorkspaceConfig,
    pub performance: EditorPerformanceConfig,
    pub quick_actions: EditorQuickActionConfig,
    pub apps: EditorCompanionAppsConfig,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            version: EDITOR_CONFIG_VERSION,
            appearance: AppearanceConfig::default(),
            workspace: EditorWorkspaceConfig::default(),
            performance: EditorPerformanceConfig::default(),
            quick_actions: EditorQuickActionConfig::default(),
            apps: EditorCompanionAppsConfig::default(),
        }
    }
}

fn sanitize_hex_color(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("#{}", hex.to_ascii_uppercase())
    } else {
        fallback.to_owned()
    }
}

impl EditorConfig {
    pub fn sanitized(mut self) -> Self {
        self.version = EDITOR_CONFIG_VERSION;
        self.appearance.ui_scale_pct = self.appearance.ui_scale_pct.clamp(75, 200);
        self.appearance.font_scale_pct = self.appearance.font_scale_pct.clamp(75, 200);
        self.appearance.custom_font_path = self
            .appearance
            .custom_font_path
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.appearance.canvas_bg_custom =
            sanitize_hex_color(&self.appearance.canvas_bg_custom, "#202024");

        self.workspace.default_doc_width = self.workspace.default_doc_width.clamp(16, 16384);
        self.workspace.default_doc_height = self.workspace.default_doc_height.clamp(16, 16384);
        self.workspace.grid_spacing_px = self.workspace.grid_spacing_px.clamp(4, 512);
        self.workspace.grid_subdivisions = self.workspace.grid_subdivisions.clamp(1, 16);
        self.workspace.grid_color = sanitize_hex_color(&self.workspace.grid_color, "#78A0DC");
        self.workspace.grid_opacity_pct = self.workspace.grid_opacity_pct.clamp(5, 100);
        self.workspace.snap_tolerance_pt = self.workspace.snap_tolerance_pt.clamp(2, 24);
        self.workspace.min_width_pt = self.workspace.min_width_pt.clamp(640, 2560);
        self.workspace.min_height_pt = self.workspace.min_height_pt.clamp(420, 1600);
        self.workspace.right_sidebar_width = self.workspace.right_sidebar_width.clamp(220, 560);

        self.performance.undo_budget_mib = self.performance.undo_budget_mib.clamp(16, 4096);
        self.performance.undo_max_steps = self.performance.undo_max_steps.clamp(4, 512);
        self.performance.cpu_tile_cache_mib = self.performance.cpu_tile_cache_mib.clamp(16, 2048);
        self.performance.gpu_tile_budget_mib = self.performance.gpu_tile_budget_mib.clamp(16, 1024);
        self.performance.thumb_cache_mib = self.performance.thumb_cache_mib.clamp(4, 256);

        self.quick_actions = self.quick_actions.sanitized();
        self.apps.viewer = self.apps.viewer.sanitized();
        self.apps.manager = self.apps.manager.sanitized();
        self
    }
}
