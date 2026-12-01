//! Independent per-application configuration (`config.json`), ephemeral window state
//! (`ui_state.json`), and I/O + Filmstrip diagnostic DTOs for `photon-image-viewer`.
//!
//! Pure data definitions (`L3 protocol`) — zero GUI, image decoder, or runtime dependencies.

use std::collections::BTreeMap;

use fw_protocol::{CompanionAppSpec, QuickSlotKind, sanitize_quick_actions};
pub use fw_protocol::{ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode, IoModeSetting};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const VIEWER_CONFIG_VERSION: u32 = 1;

fn default_config_version() -> u32 {
    VIEWER_CONFIG_VERSION
}
fn default_max_file_bytes() -> u64 {
    256 * 1024 * 1024
}
fn default_max_dimension() -> u32 {
    32_768
}
fn default_max_pixels() -> u64 {
    300_000_000
}
fn default_ram_budget_mib() -> u32 {
    512
}
fn default_true() -> bool {
    true
}
fn default_manual_bg() -> u8 {
    2
}
fn default_cache_mib() -> u16 {
    32
}
fn default_gpu_single_tex_max_edge() -> u32 {
    4096
}
fn default_gpu_tile_budget_mib() -> u16 {
    96
}
fn default_tile_height_pt() -> u16 {
    96
}
fn default_scale_pct() -> u16 {
    100
}
fn default_window_w() -> u32 {
    960
}
fn default_window_h() -> u32 {
    640
}
fn default_min_window_w() -> u32 {
    460
}
fn default_min_window_h() -> u32 {
    360
}
fn default_manga_page_gap_pt() -> u16 {
    8
}
fn default_max_screen_pct() -> u8 {
    85
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WindowInstanceMode {
    /// Open each invocation in its own independent window (`default`, `win-2`, `win-3`, ...)
    /// so multiple images can be opened and compared simultaneously.
    #[default]
    MultiWindow,
    /// Forward file opens into an already-running `"default"` window over IPC (< 5 ms).
    SingleWindowReuse,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartupWindowFitMode {
    /// Automatically size the initial window to fit the first opened image and screen resolution
    /// (preserving image aspect ratio and capping within `max_screen_pct` of monitor work area).
    #[default]
    AutoFit,
    /// Restore the last saved window dimensions from `ui_state.json`.
    RememberLastSize,
    /// Open with fixed dimensions (`fixed_width_pt` x `fixed_height_pt`).
    FixedSize,
}

/// Controls when a new Viewer window opened with an image is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartupOpenMode {
    /// Start the window while the first image is decoding.
    #[default]
    Immediate,
    /// Decode the first image and calculate the initial size before showing the window.
    DecodeFirst,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowConfig {
    #[serde(default)]
    pub instance_mode: WindowInstanceMode,
    #[serde(default)]
    pub startup_fit: StartupWindowFitMode,
    #[serde(default)]
    pub startup_open: StartupOpenMode,
    #[serde(default = "default_max_screen_pct")]
    pub max_screen_pct: u8,
    #[serde(default = "default_min_window_w")]
    pub min_width_pt: u32,
    #[serde(default = "default_min_window_h")]
    pub min_height_pt: u32,
    #[serde(default = "default_window_w")]
    pub fixed_width_pt: u32,
    #[serde(default = "default_window_h")]
    pub fixed_height_pt: u32,
    #[serde(default = "default_true")]
    pub remember_ui_state: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            instance_mode: WindowInstanceMode::MultiWindow,
            startup_fit: StartupWindowFitMode::AutoFit,
            startup_open: StartupOpenMode::Immediate,
            max_screen_pct: default_max_screen_pct(),
            min_width_pt: default_min_window_w(),
            min_height_pt: default_min_window_h(),
            fixed_width_pt: default_window_w(),
            fixed_height_pt: default_window_h(),
            remember_ui_state: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DecodeConfig {
    #[serde(default = "default_max_file_bytes")]
    pub max_file_bytes: u64,
    #[serde(default = "default_max_dimension")]
    pub max_dimension: u32,
    #[serde(default = "default_max_pixels")]
    pub max_pixels: u64,
    #[serde(default = "default_ram_budget_mib")]
    pub ram_budget_mib: u32,
    #[serde(default = "default_true")]
    pub auto_orient_exif: bool,
}

impl Default for DecodeConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: default_max_file_bytes(),
            max_dimension: default_max_dimension(),
            max_pixels: default_max_pixels(),
            ram_budget_mib: default_ram_budget_mib(),
            auto_orient_exif: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IoPolicyConfig {
    #[serde(default)]
    pub mode: IoModeSetting,
    #[serde(default = "default_true")]
    pub prefetch_enabled: bool,
    #[serde(default = "default_manual_bg")]
    pub manual_bg_concurrency: u8,
}

impl Default for IoPolicyConfig {
    fn default() -> Self {
        Self {
            mode: IoModeSetting::Auto,
            prefetch_enabled: true,
            manual_bg_concurrency: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CacheConfig {
    #[serde(default = "default_cache_mib")]
    pub thumbnail_ram_mib: u16,
    #[serde(default = "default_cache_mib")]
    pub thumbnail_gpu_mib: u16,
    #[serde(default = "default_gpu_single_tex_max_edge")]
    pub gpu_single_tex_max_edge: u32,
    #[serde(default = "default_gpu_tile_budget_mib")]
    pub gpu_tile_budget_mib: u16,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            thumbnail_ram_mib: 32,
            thumbnail_gpu_mib: 32,
            gpu_single_tex_max_edge: default_gpu_single_tex_max_edge(),
            gpu_tile_budget_mib: default_gpu_tile_budget_mib(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilmstripConfig {
    /// Defaults to `false` (OFF) so new profiles incur zero thumbnail work until toggled ON.
    #[serde(default)]
    pub default_visible: bool,
    /// Overlay translucent preview strip over bottom of canvas instead of resizing viewport.
    #[serde(default)]
    pub overlay: bool,
    #[serde(default = "default_tile_height_pt")]
    pub tile_height_pt: u16,
}

impl Default for FilmstripConfig {
    fn default() -> Self {
        Self {
            default_visible: false,
            overlay: false,
            tile_height_pt: 96,
        }
    }
}

fn default_viewport_bg_rgb() -> [u8; 3] {
    [18, 20, 24]
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewportBackground {
    #[default]
    ThemeDefault,
    Checkerboard,
    Black,
    DarkGray,
    NeutralGray,
    LightGray,
    White,
    Custom,
}

impl ViewportBackground {
    pub const ALL: [Self; 8] = [
        Self::ThemeDefault,
        Self::Checkerboard,
        Self::Black,
        Self::DarkGray,
        Self::NeutralGray,
        Self::LightGray,
        Self::White,
        Self::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ThemeDefault => "Theme",
            Self::Checkerboard => "Checkerboard",
            Self::Black => "Black",
            Self::DarkGray => "Dark Gray",
            Self::NeutralGray => "Neutral Gray",
            Self::LightGray => "Light Gray",
            Self::White => "White",
            Self::Custom => "Custom",
        }
    }

    pub const fn is_checkerboard(self) -> bool {
        matches!(self, Self::Checkerboard)
    }

    pub const fn resolve_rgb(self, custom_rgb: [u8; 3]) -> Option<[u8; 3]> {
        match self {
            Self::ThemeDefault | Self::Checkerboard => None,
            Self::Black => Some([0, 0, 0]),
            Self::DarkGray => Some([24, 24, 28]),
            Self::NeutralGray => Some([96, 96, 102]),
            Self::LightGray => Some([212, 214, 220]),
            Self::White => Some([255, 255, 255]),
            Self::Custom => Some(custom_rgb),
        }
    }
}

/// Placement mode for Viewer's unified quick toolbar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarPlacement {
    #[default]
    Top,
    Bottom,
    Hud,
}

impl ToolbarPlacement {
    pub const ALL: [Self; 3] = [Self::Top, Self::Bottom, Self::Hud];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Hud => "HUD",
        }
    }
}

/// Edge anchor when [`ToolbarPlacement::Hud`] is active.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HudAnchor {
    #[default]
    TopCenter,
    TopLeft,
    TopRight,
    BottomCenter,
    BottomLeft,
    BottomRight,
}

impl HudAnchor {
    pub const ALL: [Self; 6] = [
        Self::TopCenter,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomCenter,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::TopCenter => "Top Center",
            Self::TopLeft => "Top Left",
            Self::TopRight => "Top Right",
            Self::BottomCenter => "Bottom Center",
            Self::BottomLeft => "Bottom Left",
            Self::BottomRight => "Bottom Right",
        }
    }

    pub const fn is_bottom(self) -> bool {
        matches!(
            self,
            Self::BottomCenter | Self::BottomLeft | Self::BottomRight
        )
    }

    pub const fn is_top(self) -> bool {
        !self.is_bottom()
    }
}

/// Auto-hide vs pinned visibility behavior when [`ToolbarPlacement::Hud`] is active.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HudVisibility {
    #[default]
    AutoHide,
    Always,
}

impl HudVisibility {
    pub const ALL: [Self; 2] = [Self::AutoHide, Self::Always];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoHide => "Auto-hide",
            Self::Always => "Always",
        }
    }
}

fn default_hud_auto_hide_ms() -> u16 {
    900
}

/// Toolbar placement & floating HUD options persisted under `appearance.toolbar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ToolbarConfig {
    pub placement: ToolbarPlacement,
    pub hud_anchor: HudAnchor,
    pub hud_visibility: HudVisibility,
    #[serde(default = "default_hud_auto_hide_ms")]
    pub hud_auto_hide_ms: u16,
    pub hud_show_info_chip: bool,
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        Self {
            placement: ToolbarPlacement::Top,
            hud_anchor: HudAnchor::TopCenter,
            hud_visibility: HudVisibility::AutoHide,
            hud_auto_hide_ms: default_hud_auto_hide_ms(),
            hud_show_info_chip: false,
        }
    }
}

impl ToolbarConfig {
    pub fn sanitized(mut self) -> Self {
        self.hud_auto_hide_ms = self.hud_auto_hide_ms.clamp(300, 5000);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AppearanceConfig {
    #[serde(default)]
    pub theme_mode: ConfigThemeMode,
    #[serde(default = "default_scale_pct")]
    pub ui_scale_pct: u16,
    #[serde(default = "default_scale_pct")]
    pub font_scale_pct: u16,
    #[serde(default)]
    pub font_choice: ConfigFontChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_font_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_mono_font_path: Option<String>,
    #[serde(default)]
    pub viewport_bg: ViewportBackground,
    #[serde(default = "default_viewport_bg_rgb")]
    pub viewport_custom_rgb: [u8; 3],
    #[serde(default)]
    pub use_svg_icons: bool,
    #[serde(default)]
    pub toolbar_icon_size: ToolbarIconSize,
    #[serde(default)]
    pub toolbar: ToolbarConfig,
    #[serde(default = "default_true")]
    pub hardware_acceleration: bool,
    #[serde(default)]
    pub anti_aliasing: ConfigAntiAliasingMode,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme_mode: ConfigThemeMode::Dark,
            ui_scale_pct: 100,
            font_scale_pct: 100,
            font_choice: ConfigFontChoice::BuiltinNoto,
            custom_font_path: None,
            custom_mono_font_path: None,
            viewport_bg: ViewportBackground::ThemeDefault,
            viewport_custom_rgb: default_viewport_bg_rgb(),
            use_svg_icons: false,
            toolbar_icon_size: ToolbarIconSize::default(),
            toolbar: ToolbarConfig::default(),
            hardware_acceleration: true,
            anti_aliasing: ConfigAntiAliasingMode::Smooth,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerViewMode {
    #[default]
    Single,
    Dual,
    Vertical,
}

impl ViewerViewMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Dual => "dual",
            Self::Vertical => "vertical",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManhwaFitMode {
    #[default]
    Auto,
    Width,
    Original,
}

impl ManhwaFitMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Width => "width",
            Self::Original => "original",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReaderConfig {
    #[serde(default)]
    pub default_view_mode: ViewerViewMode,
    #[serde(default = "default_true")]
    pub manga_rtl: bool,
    #[serde(default = "default_true")]
    pub manga_cover_separate: bool,
    #[serde(default = "default_manga_page_gap_pt")]
    pub manga_page_gap_pt: u16,
    #[serde(default)]
    pub manhwa_fit_mode: ManhwaFitMode,
}

impl Default for ReaderConfig {
    fn default() -> Self {
        Self {
            default_view_mode: ViewerViewMode::Single,
            manga_rtl: true,
            manga_cover_separate: true,
            manga_page_gap_pt: default_manga_page_gap_pt(),
            manhwa_fit_mode: ManhwaFitMode::Auto,
        }
    }
}

/// Legacy `Left | Center | Right` quick-toolbar alignment (replaced by explicit `Spring` items).
/// Kept only so pre-spring `config.json` files migrate instead of losing their layout intent.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LegacyToolbarAlign {
    Left,
    Center,
    Right,
}

/// Toolbar button side in points. The shared icon renderer derives the glyph size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(from = "StoredToolbarIconSize")]
#[schemars(with = "StoredToolbarIconSize")]
pub struct ToolbarIconSize(u16);

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum StoredToolbarIconSize {
    Points(u16),
    Preset(LegacyToolbarIconSize),
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum LegacyToolbarIconSize {
    Compact,
    Default,
    Large,
    XLarge,
}

impl From<StoredToolbarIconSize> for ToolbarIconSize {
    fn from(size: StoredToolbarIconSize) -> Self {
        Self::new(match size {
            StoredToolbarIconSize::Points(points) => points,
            StoredToolbarIconSize::Preset(preset) => match preset {
                LegacyToolbarIconSize::Compact => 20,
                LegacyToolbarIconSize::Default => Self::DEFAULT_PT,
                LegacyToolbarIconSize::Large => 28,
                LegacyToolbarIconSize::XLarge => 32,
            },
        })
    }
}

impl Default for ToolbarIconSize {
    fn default() -> Self {
        Self::new(Self::DEFAULT_PT)
    }
}

impl ToolbarIconSize {
    pub const MIN_PT: u16 = 20;
    pub const MAX_PT: u16 = 256;
    pub const DEFAULT_PT: u16 = 24;

    pub fn new(points: u16) -> Self {
        Self(points.clamp(Self::MIN_PT, Self::MAX_PT))
    }

    pub const fn points(self) -> u16 {
        self.0
    }

    pub const fn button_side_pt(self) -> f32 {
        self.0 as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViewerQuickActionId {
    Separator,
    /// Horizontal flexible spacer: absorbs the leftover width and pushes everything after it to
    /// the trailing edge of the toolbar. Repeatable.
    Spring,
    #[serde(alias = "open")]
    OpenFile,
    OpenFolder,
    Refresh,
    ZoomGroup,
    ZoomIn,
    ZoomOut,
    ActualSize,
    FitWindow,
    ActionGroup,
    FlipH,
    FlipV,
    NavGroup,
    Prev,
    Fullscreen,
    Next,
    RotateLeft,
    RotateRight,
    ResetRotate,
    ViewModeGroup,
    ViewSingle,
    ViewDual,
    ViewManhwa,
    ReaderOptions,
    Filmstrip,
    ColorAdjust,
    Info,
    Inspector,
    Edit,
    /// Toggles the in-place Quick Edit sidebar (rotate / crop / flip / resize).
    QuickEdit,
    /// Opens the unified Export / Print dialog in Print mode.
    Print,
    #[serde(alias = "back_to_browser")]
    BackToManager,
}

impl ViewerQuickActionId {
    pub const ALL: [Self; 33] = [
        Self::Separator,
        Self::Spring,
        Self::OpenFile,
        Self::OpenFolder,
        Self::Refresh,
        Self::ZoomGroup,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ActualSize,
        Self::FitWindow,
        Self::ActionGroup,
        Self::FlipH,
        Self::FlipV,
        Self::NavGroup,
        Self::Prev,
        Self::Fullscreen,
        Self::Next,
        Self::RotateLeft,
        Self::RotateRight,
        Self::ResetRotate,
        Self::ViewModeGroup,
        Self::ViewSingle,
        Self::ViewDual,
        Self::ViewManhwa,
        Self::ReaderOptions,
        Self::Filmstrip,
        Self::ColorAdjust,
        Self::Info,
        Self::Inspector,
        Self::Edit,
        Self::QuickEdit,
        Self::Print,
        Self::BackToManager,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Separator => "--- Separator ---",
            Self::Spring => "--- Horizontal Spring ---",
            Self::OpenFile => "Open File (Ctrl+O)",
            Self::OpenFolder => "Open Folder (Ctrl+Shift+O)",
            Self::Refresh => "Refresh (F5)",
            Self::ZoomGroup => "Zoom Group (In / Out / 1:1 / Fit)",
            Self::ZoomIn => "Zoom In (+)",
            Self::ZoomOut => "Zoom Out (-)",
            Self::ActualSize => "Actual Size (1)",
            Self::FitWindow => "Fit Window (0 / R)",
            Self::ActionGroup => "Action Group (Flip & Rotate)",
            Self::FlipH => "Flip Horizontal (H)",
            Self::FlipV => "Flip Vertical (V)",
            Self::NavGroup => "Back / Fullscreen / Next",
            Self::Prev => "Previous Image (Left)",
            Self::Fullscreen => "Fullscreen (F11)",
            Self::Next => "Next Image (Right)",
            Self::RotateLeft => "Rotate Left ([ / Ctrl+L)",
            Self::RotateRight => "Rotate Right (] / Ctrl+R)",
            Self::ResetRotate => "Reset Transform (Shift+R)",
            Self::ViewModeGroup => "View Mode Group (Single / Manhwa / Dual / Options)",
            Self::ViewSingle => "Single Page (S)",
            Self::ViewDual => "Dual Spread (D)",
            Self::ViewManhwa => "Manhwa Strip (M)",
            Self::ReaderOptions => "Reader Options",
            Self::Filmstrip => "Filmstrip Toggle (F)",
            Self::ColorAdjust => "Color & Light (A)",
            Self::Info => "Info (I)",
            Self::Inspector => "Inspector (N)",
            Self::Edit => "Edit Image (E)",
            Self::QuickEdit => "Quick Edit (Q)",
            Self::Print => "Print (Ctrl+P)",
            Self::BackToManager => "Back to Manager",
        }
    }

    /// Plain action name without the shortcut suffix, for space-constrained lists such as the
    /// Quick Actions organizer where `label()` would be truncated mid-shortcut.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Separator => "Separator",
            Self::Spring => "Spring (push right)",
            Self::OpenFile => "Open File",
            Self::OpenFolder => "Open Folder",
            Self::Refresh => "Refresh",
            Self::ZoomGroup => "Zoom Group",
            Self::ZoomIn => "Zoom In",
            Self::ZoomOut => "Zoom Out",
            Self::ActualSize => "Actual Size 1:1",
            Self::FitWindow => "Fit Window",
            Self::ActionGroup => "Action Group",
            Self::FlipH => "Flip Horizontal",
            Self::FlipV => "Flip Vertical",
            Self::NavGroup => "Back / Full / Next",
            Self::Prev => "Previous Image",
            Self::Fullscreen => "Fullscreen",
            Self::Next => "Next Image",
            Self::RotateLeft => "Rotate Left",
            Self::RotateRight => "Rotate Right",
            Self::ResetRotate => "Reset Transform",
            Self::ViewModeGroup => "View Mode Group",
            Self::ViewSingle => "Single Page",
            Self::ViewDual => "Dual Spread",
            Self::ViewManhwa => "Manhwa Strip",
            Self::ReaderOptions => "Reader Options",
            Self::Filmstrip => "Filmstrip Toggle",
            Self::ColorAdjust => "Color & Light",
            Self::Info => "Info",
            Self::Inspector => "Inspector",
            Self::Edit => "Edit Image",
            Self::QuickEdit => "Quick Edit",
            Self::Print => "Print",
            Self::BackToManager => "Back to Manager",
        }
    }
}

fn default_viewer_quick_order() -> Vec<ViewerQuickActionId> {
    vec![
        // `Open File` is an ordinary quick action (the old separate left-edge pin is gone), so it
        // leads the first group exactly where users expect the file entry point.
        ViewerQuickActionId::OpenFile,
        ViewerQuickActionId::Refresh,
        ViewerQuickActionId::Separator,
        ViewerQuickActionId::ZoomGroup,
        ViewerQuickActionId::Separator,
        ViewerQuickActionId::ActionGroup,
        ViewerQuickActionId::Separator,
        ViewerQuickActionId::NavGroup,
        ViewerQuickActionId::Separator,
        ViewerQuickActionId::ViewModeGroup,
        ViewerQuickActionId::Spring,
        ViewerQuickActionId::Filmstrip,
        ViewerQuickActionId::ColorAdjust,
        ViewerQuickActionId::Info,
        ViewerQuickActionId::Inspector,
        ViewerQuickActionId::Separator,
        ViewerQuickActionId::QuickEdit,
        ViewerQuickActionId::Edit,
        ViewerQuickActionId::BackToManager,
    ]
}

fn default_viewer_quick_pinned() -> Vec<ViewerQuickActionId> {
    vec![
        ViewerQuickActionId::NavGroup,
        ViewerQuickActionId::QuickEdit,
        ViewerQuickActionId::Edit,
        ViewerQuickActionId::BackToManager,
    ]
}

fn deserialize_quick_action_list<'de, D>(
    deserializer: D,
) -> Result<Vec<ViewerQuickActionId>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let tokens = Vec::<String>::deserialize(deserializer)?;
    let mut out = Vec::with_capacity(tokens.len() + 8);
    let mut saw_legacy_group = false;
    let mut saw_nav = false;
    for tok in tokens {
        match tok.as_str() {
            "zoom" => {
                saw_legacy_group = true;
                out.extend_from_slice(&[
                    ViewerQuickActionId::ZoomIn,
                    ViewerQuickActionId::ZoomOut,
                    ViewerQuickActionId::ActualSize,
                    ViewerQuickActionId::FitWindow,
                ]);
            }
            "flip" => {
                saw_legacy_group = true;
                out.extend_from_slice(&[ViewerQuickActionId::FlipH, ViewerQuickActionId::FlipV]);
            }
            "rotate" => {
                saw_legacy_group = true;
                out.extend_from_slice(&[
                    ViewerQuickActionId::RotateLeft,
                    ViewerQuickActionId::RotateRight,
                    ViewerQuickActionId::ResetRotate,
                ]);
            }
            "view_modes" => {
                saw_legacy_group = true;
                out.extend_from_slice(&[
                    ViewerQuickActionId::ViewSingle,
                    ViewerQuickActionId::ViewDual,
                    ViewerQuickActionId::ViewManhwa,
                    ViewerQuickActionId::ReaderOptions,
                ]);
            }
            other => {
                let id = ViewerQuickActionId::deserialize(serde::de::value::StrDeserializer::<
                    D::Error,
                >::new(other))?;
                if matches!(
                    id,
                    ViewerQuickActionId::Prev
                        | ViewerQuickActionId::Fullscreen
                        | ViewerQuickActionId::Next
                ) {
                    saw_nav = true;
                }
                out.push(id);
            }
        }
    }
    if saw_legacy_group && !saw_nav {
        out.extend_from_slice(&[
            ViewerQuickActionId::Prev,
            ViewerQuickActionId::Fullscreen,
            ViewerQuickActionId::Next,
        ]);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ViewerQuickActionConfig {
    /// Legacy `Left | Center | Right` toolbar alignment (pre-spring layouts). Read once for
    /// migration only (`Left` -> no spring, `Center`/`Right` -> one trailing `Spring`); never
    /// written back.
    #[serde(rename = "align", default, skip_serializing_if = "Option::is_none")]
    pub legacy_align: Option<LegacyToolbarAlign>,
    /// Legacy separate left-edge Open button toggle (pre-spring layouts). Read once for
    /// migration only; never written back.
    #[serde(
        rename = "show_left_open",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub legacy_show_left_open: Option<bool>,
    #[serde(
        default = "default_viewer_quick_order",
        deserialize_with = "deserialize_quick_action_list"
    )]
    pub active: Vec<ViewerQuickActionId>,
    /// Quick actions prioritized to stay visible longer on the top toolbar before auto-collapsing
    /// into the `...` overflow menu.
    #[serde(default = "default_viewer_quick_pinned")]
    pub pinned: Vec<ViewerQuickActionId>,
}

impl Default for ViewerQuickActionConfig {
    fn default() -> Self {
        Self {
            legacy_align: None,
            legacy_show_left_open: None,
            active: default_viewer_quick_order(),
            pinned: default_viewer_quick_pinned(),
        }
    }
}

impl ViewerQuickActionConfig {
    pub fn sanitized(mut self) -> Self {
        let migrated = Self::apply_legacy_migration(self.active, self.legacy_align.take());
        self.legacy_show_left_open = None;
        let (active, pinned) = sanitize_quick_actions(migrated, self.pinned, |id| match id {
            ViewerQuickActionId::Spring => QuickSlotKind::Spring,
            ViewerQuickActionId::Separator => QuickSlotKind::Separator,
            _ => QuickSlotKind::Action,
        });
        self.active = active;
        self.pinned = pinned;
        self
    }

    /// Pre-spring configs carried a global alignment instead of explicit `Spring` items.
    /// Reproduce the same visual result: `Left` keeps the strip flush left, `Center`/`Right`
    /// insert one flexible spring before the trailing panel group (or at the end when no such
    /// group exists).
    fn apply_legacy_migration(
        active: Vec<ViewerQuickActionId>,
        legacy: Option<LegacyToolbarAlign>,
    ) -> Vec<ViewerQuickActionId> {
        let Some(legacy) = legacy else {
            return active;
        };
        if legacy == LegacyToolbarAlign::Left || active.contains(&ViewerQuickActionId::Spring) {
            return active;
        }
        // Trailing utility cluster first, then the nav group: both used to live on the side that
        // `Center`/`Right` pushed away from the reading controls.
        const TRAILING_GROUP: [ViewerQuickActionId; 9] = [
            ViewerQuickActionId::Filmstrip,
            ViewerQuickActionId::ColorAdjust,
            ViewerQuickActionId::Info,
            ViewerQuickActionId::Inspector,
            ViewerQuickActionId::Edit,
            ViewerQuickActionId::BackToManager,
            ViewerQuickActionId::Prev,
            ViewerQuickActionId::Fullscreen,
            ViewerQuickActionId::Next,
        ];
        let insert_at = active
            .iter()
            .position(|id| TRAILING_GROUP.contains(id))
            .unwrap_or(active.len());
        let mut out = active;
        // Never place a spring immediately before a trailing separator: it would orphan it.
        let mut at = insert_at;
        while at > 0 && out[at - 1] == ViewerQuickActionId::Separator {
            at -= 1;
        }
        out.insert(at, ViewerQuickActionId::Spring);
        out
    }

    pub fn contains(&self, id: ViewerQuickActionId) -> bool {
        self.active.contains(&id)
    }

    pub fn is_pinned(&self, id: ViewerQuickActionId) -> bool {
        !matches!(
            id,
            ViewerQuickActionId::Separator | ViewerQuickActionId::Spring
        ) && self.pinned.contains(&id)
    }

    pub fn is_effectively_pinned(&self, id: ViewerQuickActionId) -> bool {
        if self.is_pinned(id) {
            return true;
        }
        let parent_group = match id {
            ViewerQuickActionId::ZoomIn
            | ViewerQuickActionId::ZoomOut
            | ViewerQuickActionId::ActualSize
            | ViewerQuickActionId::FitWindow => Some(ViewerQuickActionId::ZoomGroup),
            ViewerQuickActionId::FlipH
            | ViewerQuickActionId::FlipV
            | ViewerQuickActionId::RotateLeft
            | ViewerQuickActionId::RotateRight
            | ViewerQuickActionId::ResetRotate => Some(ViewerQuickActionId::ActionGroup),
            ViewerQuickActionId::Prev
            | ViewerQuickActionId::Fullscreen
            | ViewerQuickActionId::Next => Some(ViewerQuickActionId::NavGroup),
            _ => None,
        };
        parent_group.is_some_and(|g| self.pinned.contains(&g))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ViewerCompanionAppsConfig {
    pub editor: CompanionAppSpec,
    pub manager: CompanionAppSpec,
}

fn default_source_language() -> String {
    "auto".to_owned()
}
fn default_target_language() -> String {
    "vi".to_owned()
}
fn default_translate_policy() -> TranslateLivePolicy {
    TranslateLivePolicy::Auto
}
fn default_max_region_pt() -> u16 {
    4096
}
fn default_region_timeout_s() -> u16 {
    120
}

/// When the Translate stage is allowed to run while the selection is still being dragged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranslateLivePolicy {
    /// Translate live only when the local model is warm; otherwise translate on release.
    #[default]
    Auto,
    /// Always translate live (may cold-start a local model).
    Always,
    /// Never translate live; translate committed selections only.
    Never,
}

impl TranslateLivePolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Never => "never",
        }
    }
}

/// Durable OCR & Translate region tool configuration (`config.json` -> `region`).
///
/// Forward/backward compatible: the struct is `#[serde(default)]` without
/// `deny_unknown_fields`, so configs written by older or newer builds still load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct RegionOcrConfig {
    /// Whether the Translate post-step is toggled On (OCR always runs first).
    #[serde(default)]
    pub translate_enabled: bool,
    /// Optional OCR model selector (forwarded in plugin params when set; empty = plugin default).
    #[serde(default)]
    pub ocr_model: String,
    /// `auto` lets the plugin detect the language; otherwise a BCP-47-ish tag (`en`, `ja`, ...).
    pub source_language: String,
    pub target_language: String,
    /// Preferred plugin id; empty means "first plugin that supports the operation".
    pub preferred_plugin: String,
    /// Live preview policy for the Translate stage (OCR preview is always live).
    pub translate_live: TranslateLivePolicy,
    pub show_ocr_overlay: bool,
    pub show_translation_overlay: bool,
    /// Draw text scaled to fit neatly inside each covered overlay box.
    pub fit_text_to_box: bool,
    /// Upper bound for a selection edge in canvas points (`0` = only the pixel budget applies).
    pub max_region_pt: u16,
    /// Per-job timeout in seconds (child is killed after the grace window).
    pub job_timeout_s: u16,
}

impl Default for RegionOcrConfig {
    fn default() -> Self {
        Self {
            translate_enabled: false,
            ocr_model: String::new(),
            source_language: default_source_language(),
            target_language: default_target_language(),
            preferred_plugin: String::new(),
            translate_live: default_translate_policy(),
            show_ocr_overlay: true,
            show_translation_overlay: true,
            fit_text_to_box: true,
            max_region_pt: default_max_region_pt(),
            job_timeout_s: default_region_timeout_s(),
        }
    }
}

impl RegionOcrConfig {
    pub fn sanitized(mut self) -> Self {
        self.ocr_model = self
            .ocr_model
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '/'))
            .take(128)
            .collect();
        self.source_language = sanitize_language_tag(&self.source_language, "auto");
        self.target_language = sanitize_language_tag(&self.target_language, "vi");
        self.preferred_plugin = self
            .preferred_plugin
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .take(128)
            .collect();
        self.max_region_pt = self.max_region_pt.clamp(64, 16_384);
        self.job_timeout_s = self.job_timeout_s.clamp(5, 900);
        self
    }

    pub fn plugin_choice(&self) -> Option<&str> {
        (!self.preferred_plugin.is_empty()).then_some(self.preferred_plugin.as_str())
    }
}

/// Normalize a language tag (`en`, `ja`, `zh-Hant`, or `auto`). Anything invalid falls back.
pub fn sanitize_language_tag(raw: &str, fallback: &str) -> String {
    let tag = raw.trim();
    if tag.eq_ignore_ascii_case("auto") {
        return "auto".to_owned();
    }
    let mut out = String::with_capacity(tag.len());
    for (idx, part) in tag.split(['-', '_']).enumerate() {
        if part.is_empty() || part.len() > 8 || !part.chars().all(|c| c.is_ascii_alphabetic()) {
            return fallback.to_owned();
        }
        if idx > 0 {
            out.push('-');
        }
        if idx == 0 {
            out.push_str(&part.to_ascii_lowercase());
        } else if part.len() == 4 {
            // Script subtag (`Hant`, `Latn`) keeps title case.
            out.push_str(&part[..1].to_ascii_uppercase());
            out.push_str(&part[1..].to_ascii_lowercase());
        } else {
            out.push_str(&part.to_ascii_uppercase());
        }
    }
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out
    }
}

/// Durable user & policy configuration specific to `photon-image-viewer` (`config.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerConfig {
    #[serde(default = "default_config_version")]
    pub version: u32,
    #[serde(default)]
    pub decode: DecodeConfig,
    #[serde(default)]
    pub io: IoPolicyConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub filmstrip: FilmstripConfig,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub window: WindowConfig,
    #[serde(default)]
    pub reader: ReaderConfig,
    #[serde(default)]
    pub quick_actions: ViewerQuickActionConfig,
    #[serde(default)]
    pub apps: ViewerCompanionAppsConfig,
    #[serde(default)]
    pub region: RegionOcrConfig,
}

impl Default for ViewerConfig {
    fn default() -> Self {
        Self {
            version: VIEWER_CONFIG_VERSION,
            decode: DecodeConfig::default(),
            io: IoPolicyConfig::default(),
            cache: CacheConfig::default(),
            filmstrip: FilmstripConfig::default(),
            appearance: AppearanceConfig::default(),
            window: WindowConfig::default(),
            reader: ReaderConfig::default(),
            quick_actions: ViewerQuickActionConfig::default(),
            apps: ViewerCompanionAppsConfig::default(),
            region: RegionOcrConfig::default(),
        }
    }
}

impl ViewerConfig {
    pub fn sanitized(mut self) -> Self {
        self.version = VIEWER_CONFIG_VERSION;
        self.decode.max_file_bytes = self
            .decode
            .max_file_bytes
            .clamp(64 * 1024, 1024 * 1024 * 1024);
        self.decode.max_dimension = self.decode.max_dimension.clamp(16, 65_536);
        self.decode.max_pixels = self.decode.max_pixels.clamp(256, 536_870_912);
        self.decode.ram_budget_mib = self.decode.ram_budget_mib.clamp(32, 4096);
        self.io.manual_bg_concurrency = self.io.manual_bg_concurrency.clamp(1, 4);
        self.cache.thumbnail_ram_mib = self.cache.thumbnail_ram_mib.clamp(4, 512);
        self.cache.thumbnail_gpu_mib = self.cache.thumbnail_gpu_mib.clamp(4, 512);
        self.cache.gpu_single_tex_max_edge = self.cache.gpu_single_tex_max_edge.clamp(1024, 16_384);
        self.cache.gpu_tile_budget_mib = self.cache.gpu_tile_budget_mib.clamp(16, 512);
        self.filmstrip.tile_height_pt = self.filmstrip.tile_height_pt.clamp(64, 180);
        self.appearance.ui_scale_pct = self.appearance.ui_scale_pct.clamp(75, 200);
        self.appearance.font_scale_pct = self.appearance.font_scale_pct.clamp(75, 200);
        self.appearance.toolbar = self.appearance.toolbar.sanitized();
        self.window.max_screen_pct = self.window.max_screen_pct.clamp(50, 96);
        self.window.min_width_pt = self.window.min_width_pt.clamp(380, 1920);
        self.window.min_height_pt = self.window.min_height_pt.clamp(300, 1440);
        self.window.fixed_width_pt = self
            .window
            .fixed_width_pt
            .clamp(self.window.min_width_pt, 7680);
        self.window.fixed_height_pt = self
            .window
            .fixed_height_pt
            .clamp(self.window.min_height_pt, 4320);
        self.reader.manga_page_gap_pt = self.reader.manga_page_gap_pt.clamp(0, 64);
        self.quick_actions = self.quick_actions.sanitized();
        self.apps.editor = self.apps.editor.sanitized();
        self.apps.manager = self.apps.manager.sanitized();
        self.region = self.region.sanitized();
        self
    }
}

/// Ephemeral per-instance window/panel session state (`ui_state.json`).
/// Kept compatible with Phase 2 fields if an older `ui_state.json` exists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerUiState {
    #[serde(default = "default_window_w")]
    pub window_width: u32,
    #[serde(default = "default_window_h")]
    pub window_height: u32,
    #[serde(default)]
    pub window_maximized: bool,
    #[serde(default)]
    pub show_info: bool,
    #[serde(default)]
    pub show_inspector: bool,
    #[serde(default)]
    pub show_filmstrip: bool,
    #[serde(default)]
    pub show_color_panel: bool,
    /// OCR & Translate sidebar visibility (opt-in; opened from the `View` menu).
    #[serde(default)]
    pub show_region_panel: bool,
    /// Quick Edit sidebar visibility (session-scoped, toggled by `Q` / the toolbar button).
    #[serde(default)]
    pub show_quick_edit_panel: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sidebar_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sidebar_collapsed: Vec<String>,
    /// `None` lets Viewer apply built-in defaults (panels dock by default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_floating: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sidebar_floating_rects: BTreeMap<String, [f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_monitor_w_pt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_monitor_h_pt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_native_ppp_milli: Option<u32>,
}

impl Default for ViewerUiState {
    fn default() -> Self {
        Self {
            window_width: default_window_w(),
            window_height: default_window_h(),
            window_maximized: false,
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
            last_monitor_w_pt: None,
            last_monitor_h_pt: None,
            last_native_ppp_milli: None,
        }
    }
}

impl ViewerUiState {
    pub fn from_config_defaults(cfg: &ViewerConfig) -> Self {
        Self {
            show_filmstrip: cfg.filmstrip.default_visible,
            ..Self::default()
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.window_width = self.window_width.clamp(380, 7680);
        self.window_height = self.window_height.clamp(300, 4320);
        self
    }
}

/// Sanitized adaptive I/O diagnostics exposed via `ViewerQuery::IoDiagnostics` and `ViewerState`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct IoDiagnostics {
    pub configured_mode: IoModeSetting,
    pub effective_profile: String,
    pub detected_medium: String,
    pub fs_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotational: Option<bool>,
    pub bg_concurrency_limit: usize,
    pub prefetch_allowed: bool,
    pub fg_inflight: usize,
    pub bg_inflight: usize,
    pub deferred_bg_admissions: u64,
    pub observed_read_ema_ms: f64,
    pub observed_samples: u64,
    pub prefetch_hits: u64,
}

/// Sanitized GUI filmstrip & thumbnail pipeline diagnostics (no pixel data or full paths).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilmstripDiagnostics {
    pub visible: bool,
    pub visibility_epoch: u64,
    pub collection_epoch: u64,
    pub playlist_len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_item_id: Option<u64>,
    pub viewport_range: [usize; 2],
    pub overscan_range: [usize; 2],
    pub target_bucket_px: u32,
    pub demanded_count: usize,
    pub queued_visible: usize,
    pub queued_overscan: usize,
    pub inflight_workers: usize,
    pub ready_visible_count: usize,
    pub ram_cache_entries: usize,
    pub ram_cache_bytes: usize,
    pub ram_cache_budget_bytes: usize,
    pub ram_cache_hits: u64,
    pub ram_cache_misses: u64,
    pub gpu_cache_entries: usize,
    pub gpu_cache_bytes: usize,
    pub gpu_cache_budget_bytes: usize,
    pub negative_cache_entries: usize,
    pub error_count: u64,
    pub stale_or_cancelled_count: u64,
    pub last_decode_ms: f64,
    pub last_frame_uploads: usize,
}

/// Sanitized Glow canvas & tiled/LOD viewport diagnostics (zero pixel buffers).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewportDiagnostics {
    pub render_tier: String,
    pub gl_max_texture_size: u32,
    pub image_width: u32,
    pub image_height: u32,
    pub overview_width: u32,
    pub overview_height: u32,
    pub active_lod: u8,
    pub pyramid_levels: usize,
    pub tiles_cached_gpu: usize,
    pub tiles_gpu_bytes: usize,
    pub tiles_gpu_budget_bytes: usize,
    pub tiles_uploaded_total: u64,
    pub tiles_evicted_total: u64,
    pub gl_sub_image_reuses: u64,
    pub single_tex_uploads: u64,
    pub ui_frames_rendered: u64,
    pub last_decode_ms: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_grouped_quick_actions_migrate_to_individual_actions_with_pinned_defaults() {
        let json = r#"{
            "align": "right",
            "show_left_open": false,
            "active": ["open", "zoom", "separator", "rotate", "back_to_browser"]
        }"#;
        let parsed: ViewerQuickActionConfig =
            serde_json::from_str(json).expect("legacy config deserializes");
        let sanitized = parsed.sanitized();
        // `align: right` migrates to one flexible spring so the trailing group stays flush right.
        assert_eq!(sanitized.legacy_align, None);
        assert_eq!(sanitized.legacy_show_left_open, None);
        let spring_at = sanitized
            .active
            .iter()
            .position(|id| *id == ViewerQuickActionId::Spring)
            .unwrap_or_else(|| panic!("no spring in {:?}", sanitized.active));
        let back_at = sanitized
            .active
            .iter()
            .position(|id| *id == ViewerQuickActionId::BackToManager)
            .unwrap();
        assert!(spring_at < back_at, "{:?}", sanitized.active);
        assert_eq!(
            sanitized
                .active
                .iter()
                .filter(|id| **id == ViewerQuickActionId::Spring)
                .count(),
            1
        );
        assert!(sanitized.contains(ViewerQuickActionId::OpenFile));
        assert!(sanitized.contains(ViewerQuickActionId::ZoomIn));
        assert!(sanitized.contains(ViewerQuickActionId::ZoomOut));
        assert!(sanitized.contains(ViewerQuickActionId::ActualSize));
        assert!(sanitized.contains(ViewerQuickActionId::FitWindow));
        assert!(sanitized.contains(ViewerQuickActionId::RotateLeft));
        assert!(sanitized.contains(ViewerQuickActionId::RotateRight));
        assert!(sanitized.contains(ViewerQuickActionId::ResetRotate));
        assert!(sanitized.contains(ViewerQuickActionId::Prev));
        assert!(sanitized.contains(ViewerQuickActionId::Fullscreen));
        assert!(sanitized.contains(ViewerQuickActionId::Next));
        assert!(sanitized.is_effectively_pinned(ViewerQuickActionId::Prev));
        assert!(sanitized.is_effectively_pinned(ViewerQuickActionId::Fullscreen));
        assert!(sanitized.is_effectively_pinned(ViewerQuickActionId::Next));

        let def_cfg = ViewerQuickActionConfig::default();
        assert!(def_cfg.contains(ViewerQuickActionId::ZoomGroup));
        assert!(def_cfg.contains(ViewerQuickActionId::ActionGroup));
        assert!(def_cfg.contains(ViewerQuickActionId::NavGroup));
        assert!(def_cfg.contains(ViewerQuickActionId::Edit));
        assert!(def_cfg.is_pinned(ViewerQuickActionId::Edit));
        assert!(def_cfg.is_pinned(ViewerQuickActionId::NavGroup));
    }

    #[test]
    fn full_viewer_config_from_a_pre_spring_file_rewrites_clean_and_keeps_layout_intent() {
        // A real pre-spring `config.json`: toolbar alignment + left-Open pin + loose view modes.
        let json = r#"{
            "version": 1,
            "appearance": {"theme_mode": "light"},
            "quick_actions": {
                "align": "center",
                "show_left_open": true,
                "active": ["open", "refresh", "separator", "view_single", "view_dual", "view_manhwa", "reader_options", "inspector"],
                "pinned": ["inspector", "back_to_browser"]
            }
        }"#;
        let loaded: ViewerConfig = serde_json::from_str(json).expect("legacy config loads");
        let clean = loaded.clone().sanitized();
        // Migration is consumed and must not re-trigger on the next load.
        assert_eq!(clean.quick_actions.legacy_align, None);
        assert_eq!(clean.quick_actions.legacy_show_left_open, None);
        assert_eq!(
            clean
                .quick_actions
                .active
                .iter()
                .filter(|id| **id == ViewerQuickActionId::Spring)
                .count(),
            1,
            "{:?}",
            clean.quick_actions.active
        );
        assert!(clean.quick_actions.contains(ViewerQuickActionId::OpenFile));
        assert!(
            clean
                .quick_actions
                .contains(ViewerQuickActionId::ViewSingle)
        );
        assert_eq!(
            clean.appearance.toolbar_icon_size,
            ToolbarIconSize::default()
        );

        let written = serde_json::to_string_pretty(&clean).unwrap();
        assert!(!written.contains("\"align\""), "{written}");
        assert!(!written.contains("show_left_open"), "{written}");
        assert!(!written.contains("legacy_"), "{written}");
        // Reloading the rewritten file is a fixed point.
        let reparsed: ViewerConfig = serde_json::from_str(&written).unwrap();
        assert_eq!(reparsed.sanitized(), clean);
    }

    #[test]
    fn legacy_left_align_migrates_without_a_spring() {
        let json =
            r#"{"align": "left", "show_left_open": true, "active": ["refresh", "inspector"]}"#;
        let parsed: ViewerQuickActionConfig =
            serde_json::from_str(json).expect("legacy config deserializes");
        let sanitized = parsed.sanitized();
        assert!(!sanitized.contains(ViewerQuickActionId::Spring));
        assert_eq!(
            sanitized.active,
            vec![ViewerQuickActionId::Refresh, ViewerQuickActionId::Inspector]
        );
    }

    #[test]
    fn springs_are_repeatable_but_collapse_at_edges_and_in_runs() {
        let cfg = ViewerQuickActionConfig {
            active: vec![
                ViewerQuickActionId::Spring,
                ViewerQuickActionId::Refresh,
                ViewerQuickActionId::Spring,
                ViewerQuickActionId::Spring,
                ViewerQuickActionId::Inspector,
                ViewerQuickActionId::Spring,
            ],
            ..ViewerQuickActionConfig::default()
        }
        .sanitized();
        assert_eq!(
            cfg.active,
            vec![
                ViewerQuickActionId::Refresh,
                ViewerQuickActionId::Spring,
                ViewerQuickActionId::Inspector
            ]
        );
        assert!(
            cfg.pinned
                .iter()
                .all(|id| *id != ViewerQuickActionId::Spring)
        );
    }

    #[test]
    fn default_quick_order_has_one_spring_between_reading_and_panel_groups() {
        let cfg = ViewerQuickActionConfig::default();
        let springs: Vec<usize> = cfg
            .active
            .iter()
            .enumerate()
            .filter(|(_, id)| **id == ViewerQuickActionId::Spring)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(springs.len(), 1, "{:?}", cfg.active);
        assert!(cfg.contains(ViewerQuickActionId::ViewModeGroup));
        assert!(!cfg.contains(ViewerQuickActionId::ViewSingle));
        assert_eq!(cfg.legacy_align, None);
    }

    #[test]
    fn serialized_quick_config_drops_legacy_layout_keys() {
        let json = serde_json::to_string(&ViewerQuickActionConfig::default()).unwrap();
        assert!(!json.contains("legacy_align"), "{json}");
        assert!(!json.contains("show_left_open"), "{json}");
        assert!(!json.contains("\"align\""), "{json}");
    }

    #[test]
    fn toolbar_icon_size_reads_legacy_presets_and_round_trips_points() {
        for (preset, points) in [
            ("compact", 20),
            ("default", 24),
            ("large", 28),
            ("x_large", 32),
        ] {
            let size: ToolbarIconSize = serde_json::from_value(serde_json::json!(preset)).unwrap();
            assert_eq!(size.points(), points);
        }
        for points in [20, 24, 53, 256] {
            let size = ToolbarIconSize::new(points);
            let encoded = serde_json::to_value(size).unwrap();
            assert_eq!(encoded, serde_json::json!(points));
            assert_eq!(
                serde_json::from_value::<ToolbarIconSize>(encoded).unwrap(),
                size
            );
        }
        assert_eq!(
            serde_json::from_str::<ToolbarIconSize>("1000")
                .unwrap()
                .points(),
            256
        );
        assert_eq!(
            serde_json::from_str::<ToolbarIconSize>("0")
                .unwrap()
                .points(),
            20
        );
        assert_eq!(AppearanceConfig::default().toolbar_icon_size.points(), 24);
        assert!(serde_json::from_str::<ToolbarIconSize>(r#""gigantic""#).is_err());

        let legacy_cfg: ViewerConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy_cfg.appearance.toolbar, ToolbarConfig::default());

        let dirty_hud = ToolbarConfig {
            placement: ToolbarPlacement::Hud,
            hud_anchor: HudAnchor::BottomCenter,
            hud_visibility: HudVisibility::Always,
            hud_auto_hide_ms: 50,
            hud_show_info_chip: true,
        }
        .sanitized();
        assert_eq!(dirty_hud.hud_auto_hide_ms, 300);
        let over = ToolbarConfig {
            hud_auto_hide_ms: 60_000,
            ..dirty_hud
        }
        .sanitized();
        assert_eq!(over.hud_auto_hide_ms, 5000);
    }

    #[test]
    fn region_config_defaults_and_sanitization_are_stable() {
        let cfg = RegionOcrConfig::default();
        assert_eq!(cfg.source_language, "auto");
        assert_eq!(cfg.target_language, "vi");
        assert!(cfg.show_ocr_overlay && cfg.show_translation_overlay);
        assert_eq!(cfg.translate_live, TranslateLivePolicy::Auto);
        assert!(cfg.plugin_choice().is_none());

        let cleaned = RegionOcrConfig {
            source_language: " EN-us ".to_owned(),
            target_language: "zh_hant".to_owned(),
            preferred_plugin: " org.photon.ocr-translate ".to_owned(),
            max_region_pt: 5,
            job_timeout_s: 10_000,
            ..RegionOcrConfig::default()
        }
        .sanitized();
        assert_eq!(cleaned.source_language, "en-US");
        assert_eq!(cleaned.target_language, "zh-Hant");
        assert_eq!(cleaned.preferred_plugin, "org.photon.ocr-translate");
        assert_eq!(cleaned.plugin_choice(), Some("org.photon.ocr-translate"));
        assert_eq!(cleaned.max_region_pt, 64);
        assert_eq!(cleaned.job_timeout_s, 900);
    }

    #[test]
    fn region_config_is_absent_from_legacy_config_and_tolerates_unknown_keys() {
        let legacy = r#"{"version": 1, "decode": {"max_dimension": 2048}}"#;
        let parsed: ViewerConfig = serde_json::from_str(legacy).expect("legacy config loads");
        assert_eq!(parsed.decode.max_dimension, 2048);
        assert_eq!(parsed.region, RegionOcrConfig::default());

        let future = r#"{"region": {"target_language": "ja", "future_field": true}}"#;
        let parsed: ViewerConfig = serde_json::from_str(future).expect("unknown keys tolerated");
        assert_eq!(parsed.region.target_language, "ja");
    }

    #[test]
    fn invalid_language_tags_fall_back() {
        assert_eq!(sanitize_language_tag("!!", "auto"), "auto");
        assert_eq!(sanitize_language_tag("", "vi"), "vi");
        assert_eq!(sanitize_language_tag("AUTO", "vi"), "auto");
        assert_eq!(sanitize_language_tag("ja", "vi"), "ja");
        assert_eq!(sanitize_language_tag("en-GB", "vi"), "en-GB");
    }
}
