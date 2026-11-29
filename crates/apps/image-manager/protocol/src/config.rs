//! Independent per-app persistent `config.json` schema for `photon-image-manager`
//! (`~/.config/photon-image-manager[-dev]/config.json`), cleanly isolated from Viewer/Editor
//! and separate from session-only GUI panel visibility.

use fw_protocol::{CompanionAppMode, CompanionAppSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MANAGER_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigThemeMode {
    Dark,
    Light,
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFontChoice {
    #[default]
    BuiltinNotoSans,
    SystemDefault,
    CustomFile,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManagerViewMode {
    #[default]
    Grid,
    List,
    Details,
}

impl ManagerViewMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
            Self::Details => "details",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManagerThumbSize {
    Xs,
    S,
    #[default]
    M,
    L,
    Xl,
}

impl ManagerThumbSize {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xs => "xs",
            Self::S => "s",
            Self::M => "m",
            Self::L => "l",
            Self::Xl => "xl",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManagerSortField {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

impl ManagerSortField {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Modified => "modified",
            Self::Size => "size",
            Self::Kind => "kind",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManagerSortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IoModeSetting {
    #[default]
    Auto,
    Fast,
    Conservative,
    Manual,
}

impl IoModeSetting {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fast => "fast",
            Self::Conservative => "conservative",
            Self::Manual => "manual",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConfigAntiAliasingMode {
    Off,
    #[default]
    Smooth,
    HighQuality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ConfigThemeMode::Dark,
            ui_scale_pct: 100,
            font_scale_pct: 100,
            font_choice: ConfigFontChoice::BuiltinNotoSans,
            custom_font_path: None,
            use_svg_icons: false,
            hardware_acceleration: true,
            anti_aliasing: ConfigAntiAliasingMode::Smooth,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartupFolderMode {
    #[default]
    LastFolder,
    CustomFolder,
    DefaultPictures,
}

impl StartupFolderMode {
    pub const ALL: [Self; 3] = [Self::LastFolder, Self::CustomFolder, Self::DefaultPictures];

    pub const fn label(self) -> &'static str {
        match self {
            Self::LastFolder => "Reopen Last Folder",
            Self::CustomFolder => "Open Custom Folder",
            Self::DefaultPictures => "Default (Pictures / Home)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManagerQuickActionId {
    Separator,
    OpenFolder,
    Copy,
    Paste,
    Rename,
    Trash,
    Refresh,
}

impl ManagerQuickActionId {
    pub const ALL: [Self; 7] = [
        Self::Separator,
        Self::OpenFolder,
        Self::Copy,
        Self::Paste,
        Self::Rename,
        Self::Trash,
        Self::Refresh,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Separator => "--- Separator ---",
            Self::OpenFolder => "Open Folder (Ctrl+O)",
            Self::Copy => "Copy (Ctrl+C)",
            Self::Paste => "Paste (Ctrl+V)",
            Self::Rename => "Rename (F2)",
            Self::Trash => "Move to Trash (Del)",
            Self::Refresh => "Refresh (F5)",
        }
    }

    /// Plain action name without the shortcut suffix, for space-constrained lists such as the
    /// Quick Actions organizer where `label()` would be truncated mid-shortcut.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Separator => "Separator",
            Self::OpenFolder => "Open Folder",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Rename => "Rename",
            Self::Trash => "Move to Trash",
            Self::Refresh => "Refresh",
        }
    }
}

fn default_manager_quick_order() -> Vec<ManagerQuickActionId> {
    vec![
        ManagerQuickActionId::OpenFolder,
        ManagerQuickActionId::Copy,
        ManagerQuickActionId::Paste,
        ManagerQuickActionId::Rename,
        ManagerQuickActionId::Trash,
        ManagerQuickActionId::Refresh,
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ManagerQuickActionConfig {
    #[serde(default = "default_manager_quick_order")]
    pub active: Vec<ManagerQuickActionId>,
}

impl Default for ManagerQuickActionConfig {
    fn default() -> Self {
        Self {
            active: default_manager_quick_order(),
        }
    }
}

impl ManagerQuickActionConfig {
    pub fn sanitized(mut self) -> Self {
        let mut dedup = Vec::with_capacity(self.active.len());
        for id in self.active.drain(..) {
            if id == ManagerQuickActionId::Separator || !dedup.contains(&id) {
                dedup.push(id);
            }
        }
        self.active = dedup;
        self
    }

    pub fn contains(&self, id: ManagerQuickActionId) -> bool {
        self.active.contains(&id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ManagerBehaviorConfig {
    pub default_view_mode: ManagerViewMode,
    pub default_thumb_size: ManagerThumbSize,
    pub default_sort_field: ManagerSortField,
    pub default_sort_order: ManagerSortOrder,
    pub show_hidden: bool,
    pub startup_folder_mode: StartupFolderMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_startup_folder: Option<String>,
    #[serde(default = "default_true")]
    pub remember_ui_state: bool,
    pub remember_last_folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_folder: Option<String>,
    pub left_sidebar_width: u16,
    pub right_sidebar_width: u16,
    pub min_width_pt: u16,
    pub min_height_pt: u16,
    pub window_width: u16,
    pub window_height: u16,
    pub favorites: Vec<String>,
}

impl Default for ManagerBehaviorConfig {
    fn default() -> Self {
        Self {
            default_view_mode: ManagerViewMode::Grid,
            default_thumb_size: ManagerThumbSize::M,
            default_sort_field: ManagerSortField::Name,
            default_sort_order: ManagerSortOrder::Asc,
            show_hidden: false,
            startup_folder_mode: StartupFolderMode::LastFolder,
            custom_startup_folder: None,
            remember_ui_state: true,
            remember_last_folder: true,
            last_folder: None,
            left_sidebar_width: 268,
            right_sidebar_width: 280,
            min_width_pt: 640,
            min_height_pt: 440,
            window_width: 1280,
            window_height: 840,
            favorites: default_favorites(),
        }
    }
}

fn default_favorites() -> Vec<String> {
    let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let home_path = std::path::PathBuf::from(home);
    let mut out = Vec::new();
    for candidate in [
        home_path.join("Pictures"),
        home_path.join("Downloads"),
        home_path.join("Desktop"),
        home_path,
    ] {
        if candidate.is_dir() {
            let s = candidate.to_string_lossy().into_owned();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ManagerCacheConfig {
    pub thumb_ram_budget_mib: u32,
    pub thumb_gpu_budget_mib: u32,
    pub thumb_disk_budget_mib: u32,
    pub io_mode: IoModeSetting,
    pub worker_threads: u8,
}

impl Default for ManagerCacheConfig {
    fn default() -> Self {
        Self {
            thumb_ram_budget_mib: 64,
            thumb_gpu_budget_mib: 64,
            thumb_disk_budget_mib: 256,
            io_mode: IoModeSetting::Auto,
            worker_threads: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ManagerCompanionAppsConfig {
    pub viewer: CompanionAppSpec,
    pub editor: CompanionAppSpec,
    pub manager: CompanionAppSpec,
}

impl Default for ManagerCompanionAppsConfig {
    fn default() -> Self {
        Self {
            viewer: CompanionAppSpec::default(),
            editor: CompanionAppSpec::default(),
            manager: CompanionAppSpec {
                mode: CompanionAppMode::SystemDefault,
                custom_command: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ManagerConfig {
    pub config_version: u32,
    pub appearance: AppearanceConfig,
    #[serde(alias = "browser")]
    pub manager: ManagerBehaviorConfig,
    pub cache: ManagerCacheConfig,
    pub quick_actions: ManagerQuickActionConfig,
    pub apps: ManagerCompanionAppsConfig,
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            config_version: MANAGER_CONFIG_VERSION,
            appearance: AppearanceConfig::default(),
            manager: ManagerBehaviorConfig::default(),
            cache: ManagerCacheConfig::default(),
            quick_actions: ManagerQuickActionConfig::default(),
            apps: ManagerCompanionAppsConfig::default(),
        }
    }
}

impl ManagerConfig {
    pub fn sanitized(mut self) -> Self {
        self.config_version = MANAGER_CONFIG_VERSION;
        self.appearance.ui_scale_pct = self.appearance.ui_scale_pct.clamp(75, 200);
        self.appearance.font_scale_pct = self.appearance.font_scale_pct.clamp(75, 200);
        self.manager.left_sidebar_width = self.manager.left_sidebar_width.clamp(170, 520);
        self.manager.right_sidebar_width = self.manager.right_sidebar_width.clamp(210, 560);
        self.manager.min_width_pt = self.manager.min_width_pt.clamp(480, 1920);
        self.manager.min_height_pt = self.manager.min_height_pt.clamp(360, 1440);
        self.manager.window_width = self
            .manager
            .window_width
            .clamp(self.manager.min_width_pt, 4096);
        self.manager.window_height = self
            .manager
            .window_height
            .clamp(self.manager.min_height_pt, 4096);
        self.manager.custom_startup_folder = self
            .manager
            .custom_startup_folder
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.manager.remember_last_folder =
            self.manager.startup_folder_mode == StartupFolderMode::LastFolder;
        self.cache.thumb_ram_budget_mib = self.cache.thumb_ram_budget_mib.clamp(16, 1024);
        self.cache.thumb_gpu_budget_mib = self.cache.thumb_gpu_budget_mib.clamp(16, 1024);
        self.cache.thumb_disk_budget_mib = self.cache.thumb_disk_budget_mib.clamp(16, 4096);
        self.cache.worker_threads = self.cache.worker_threads.clamp(1, 8);
        self.quick_actions = self.quick_actions.sanitized();
        self.apps.viewer = self.apps.viewer.sanitized();
        self.apps.editor = self.apps.editor.sanitized();
        self.apps.manager = self.apps.manager.sanitized();
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ThumbDiagnostics {
    pub ram_cache_entries: usize,
    pub ram_cache_bytes: usize,
    pub gpu_cache_entries: usize,
    pub gpu_cache_bytes: usize,
    pub queued_requests: usize,
    pub active_workers: usize,
    pub cache_hits: u64,
    pub disk_cache_hits: u64,
    pub cache_misses: u64,
    pub last_frame_uploads: usize,
}
