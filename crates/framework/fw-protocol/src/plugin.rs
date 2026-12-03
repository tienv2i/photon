//! Domain-agnostic plugin contracts shared by framework runners, host adapters,
//! CLI/MCP surfaces, and out-of-process plugin authors.
//!
//! Phase A scope: manifest, capability identifiers, region snapshot/geometry
//! descriptors, OCR/translation result payloads, and bounded NDJSON messages.
//! Process lifecycle and manifest discovery live in `fw-shell`/host code so this
//! module stays dependency-light (no runtime, GUI, or image decoder).

use std::collections::BTreeMap;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Plugin API version accepted by this framework contract.
pub const PLUGIN_API_VERSION: &str = "1.0";

/// Version of the NDJSON message schema.
pub const PLUGIN_SCHEMA_VERSION: u32 = 1;

/// Maximum size of one NDJSON frame (matches `fw-shell::MAX_STDIO_FRAME_BYTES`).
pub const MAX_PLUGIN_FRAME_BYTES: usize = 1024 * 1024;

// ---------------------------------------------------------------------------
// Capabilities
// ---------------------------------------------------------------------------

/// Plugin receives a regular file path (not an archive/PDF virtual entry).
pub const CAP_FILE_PATH: &str = "photon.cap.file_path.v1";
/// Plugin receives progress/cancel lifecycle messages.
pub const CAP_PROGRESS_CANCEL: &str = "photon.cap.progress_cancel.v1";
/// Plugin may request the host to open output paths.
pub const CAP_OPEN_OUTPUT: &str = "photon.cap.open_output.v1";
/// Plugin may publish inspector key/value sections.
pub const CAP_INSPECTOR_KV: &str = "photon.cap.inspector_kv.v1";
/// Plugin receives a normalized raster snapshot of a selected image region.
pub const CAP_REGION_SNAPSHOT: &str = "photon.cap.region_snapshot.v1";
/// Plugin receives normalized source/display geometry for a selected region.
pub const CAP_REGION_GEOMETRY: &str = "photon.cap.region_geometry.v1";
/// Plugin returns OCR text blocks for a region.
pub const CAP_OCR_BLOCKS: &str = "photon.cap.ocr_blocks.v1";
/// Plugin returns translated segments for OCR blocks.
pub const CAP_TRANSLATION: &str = "photon.cap.translation.v1";
/// Plugin may report detected/source/target language metadata.
pub const CAP_LANGUAGE_METADATA: &str = "photon.cap.language_metadata.v1";
/// Plugin may register a declarative sidebar panel in supported host applications.
pub const CAP_UI_SIDEBAR_PANEL: &str = "photon.cap.ui_sidebar_panel.v1";
/// Plugin may register a declarative quick action button in host toolbars.
pub const CAP_UI_QUICK_ACTION: &str = "photon.cap.ui_quick_action.v1";
/// Plugin may register declarative items in host context menus.
pub const CAP_UI_CONTEXT_MENU: &str = "photon.cap.ui_context_menu.v1";
/// Plugin may register declarative items in host options or workspace menus.
pub const CAP_UI_OPTIONS_MENU: &str = "photon.cap.ui_options_menu.v1";
/// Plugin receives currently selected file or entry paths from the host.
pub const CAP_SELECTION_PATHS: &str = "photon.cap.selection_paths.v1";
/// Plugin receives active document or canvas metadata from the host.
pub const CAP_DOCUMENT_META: &str = "photon.cap.document_meta.v1";
/// Plugin may request the host Editor to import a generated image or layer path.
pub const CAP_IMPORT_LAYER: &str = "photon.cap.import_layer.v1";
/// Plugin may publish or update region overlay results on the canvas.
pub const CAP_REGION_OVERLAY: &str = "photon.cap.region_overlay.v1";

/// All capabilities currently understood by the framework.
pub const KNOWN_CAPABILITIES: &[&str] = &[
    CAP_FILE_PATH,
    CAP_PROGRESS_CANCEL,
    CAP_OPEN_OUTPUT,
    CAP_INSPECTOR_KV,
    CAP_REGION_SNAPSHOT,
    CAP_REGION_GEOMETRY,
    CAP_OCR_BLOCKS,
    CAP_TRANSLATION,
    CAP_LANGUAGE_METADATA,
    CAP_UI_SIDEBAR_PANEL,
    CAP_UI_QUICK_ACTION,
    CAP_UI_CONTEXT_MENU,
    CAP_UI_OPTIONS_MENU,
    CAP_SELECTION_PATHS,
    CAP_DOCUMENT_META,
    CAP_IMPORT_LAYER,
    CAP_REGION_OVERLAY,
];

// ---------------------------------------------------------------------------
// Target applications, hooks & operations
// ---------------------------------------------------------------------------

/// Target Photon suite application where a plugin or contribution applies.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginTargetApp {
    Viewer,
    Manager,
    Editor,
}

impl PluginTargetApp {
    pub const ALL: [Self; 3] = [Self::Viewer, Self::Manager, Self::Editor];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Manager => "manager",
            Self::Editor => "editor",
        }
    }
}

impl std::fmt::Display for PluginTargetApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Hook invoked for a whole-image action (Phase 1 plugin engine).
pub const HOOK_IMAGE_ACTION: &str = "viewer.image_action";
/// Hook invoked for a selected image region (Phase 2 OCR/Translate).
pub const HOOK_IMAGE_REGION_ACTION: &str = "viewer.image_region_action.v1";
/// Hook invoked for selected file/folder entries in Photon Image Manager.
pub const HOOK_MANAGER_ENTRY_ACTION: &str = "manager.entry_action.v1";
/// Hook invoked for an active document/layer in Photon Image Editor.
pub const HOOK_EDITOR_DOCUMENT_ACTION: &str = "editor.document_action.v1";
/// Generic cross-app action hook used by declarative plugin actions.
pub const HOOK_PHOTON_ACTION: &str = "photon.action.v1";

/// Plugin hook identifier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginHook {
    #[default]
    ImageAction,
    ImageRegionAction,
    ManagerEntryAction,
    EditorDocumentAction,
    PhotonAction,
}

impl PluginHook {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ImageAction => HOOK_IMAGE_ACTION,
            Self::ImageRegionAction => HOOK_IMAGE_REGION_ACTION,
            Self::ManagerEntryAction => HOOK_MANAGER_ENTRY_ACTION,
            Self::EditorDocumentAction => HOOK_EDITOR_DOCUMENT_ACTION,
            Self::PhotonAction => HOOK_PHOTON_ACTION,
        }
    }
}

impl std::fmt::Display for PluginHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Region operation requested by the host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegionOperation {
    #[default]
    Ocr,
    Translate,
    OcrTranslate,
}

impl RegionOperation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::Translate => "translate",
            Self::OcrTranslate => "ocr_translate",
        }
    }
}

impl std::fmt::Display for RegionOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

/// Plugin availability after capability negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginAvailability {
    Available,
    Incompatible { missing: Vec<String> },
}

impl PluginAvailability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

/// Model execution model declared by a plugin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginModelRuntime {
    #[default]
    Local,
    Remote,
    Hybrid,
}

/// Lazy lifecycle policy declared by a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginRuntime {
    #[serde(default = "default_true")]
    pub lazy_init: bool,
    #[serde(default = "default_true")]
    pub keep_warm: bool,
    #[serde(default = "default_idle_shutdown_ms")]
    pub idle_shutdown_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_group: Option<String>,
}

impl Default for PluginRuntime {
    fn default() -> Self {
        Self {
            lazy_init: true,
            keep_warm: true,
            idle_shutdown_ms: default_idle_shutdown_ms(),
            runtime_group: None,
        }
    }
}

const fn default_idle_shutdown_ms() -> u64 {
    300_000
}

const fn default_true() -> bool {
    true
}

/// Declarative parameter kind rendered by the host UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginParamKind {
    Bool,
    Int,
    Float,
    Enum,
    Color,
    Text,
    Path,
    Language,
}

/// Condition checked against sibling parameter values to enable or show a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginParamCondition {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_equals: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub one_of: Vec<String>,
}

impl PluginParamCondition {
    /// Evaluate this condition against serialized JSON parameter values.
    pub fn matches(&self, params: &BTreeMap<String, serde_json::Value>) -> bool {
        let actual = params
            .get(&self.key)
            .map(|v| match v {
                serde_json::Value::Null => String::new(),
                serde_json::Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        if let Some(expected) = &self.equals
            && actual != *expected
        {
            return false;
        }
        if let Some(forbidden) = &self.not_equals
            && actual == *forbidden
        {
            return false;
        }
        self.one_of.is_empty() || self.one_of.iter().any(|v| v == &actual)
    }
}

fn default_show_in_settings() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// One declarative plugin parameter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginParamSpec {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: PluginParamKind,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub option_labels: BTreeMap<String, String>,
    #[serde(default)]
    pub options_from_models: bool,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_when: Option<PluginParamCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<PluginParamCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_with: Option<String>,
    #[serde(default)]
    pub invalidates_active_job: bool,
    #[serde(default = "default_show_in_settings", skip_serializing_if = "is_true")]
    pub show_in_settings: bool,
}

/// One downloadable AI model declared in `plugin.json` (`models: [...]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginModelSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_ram_mib: Option<u32>,
}

/// Optional per-application manifest overrides so one plugin can declare distinct
/// hooks, required/optional capabilities, and default parameters per Photon app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginAppProfile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub default_params: BTreeMap<String, serde_json::Value>,
}

/// Persisted per-plugin user state (enabled/disabled toggle + configured parameters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginUserEntryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_bin: Option<String>,
}

impl Default for PluginUserEntryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            params: BTreeMap::new(),
            python_bin: None,
        }
    }
}

/// Shared user plugin enablement & parameter store (`plugins_state.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginsUserConfig {
    pub plugins: BTreeMap<String, PluginUserEntryConfig>,
    /// Optional global Python interpreter path shared across Python plugins (`None` = auto/shared venv).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_bin: Option<String>,
}

impl PluginsUserConfig {
    pub fn is_enabled(&self, plugin_id: &str) -> bool {
        self.plugins.get(plugin_id).is_none_or(|e| e.enabled)
    }

    pub fn set_enabled(&mut self, plugin_id: &str, enabled: bool) {
        self.plugins
            .entry(plugin_id.to_owned())
            .or_default()
            .enabled = enabled;
    }

    pub fn params_for(&self, plugin_id: &str) -> BTreeMap<String, serde_json::Value> {
        self.plugins
            .get(plugin_id)
            .map(|e| e.params.clone())
            .unwrap_or_default()
    }

    pub fn set_params(&mut self, plugin_id: &str, params: BTreeMap<String, serde_json::Value>) {
        self.plugins.entry(plugin_id.to_owned()).or_default().params = params;
    }

    pub fn python_bin_for(&self, plugin_id: &str) -> Option<&str> {
        self.plugins
            .get(plugin_id)
            .and_then(|e| e.python_bin.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn set_python_bin(&mut self, python_bin: Option<String>) {
        self.python_bin = python_bin
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
    }

    pub fn set_plugin_python_bin(&mut self, plugin_id: &str, python_bin: Option<String>) {
        self.plugins
            .entry(plugin_id.to_owned())
            .or_default()
            .python_bin = python_bin
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
    }
}

/// Sidebar dock edge for a declarative plugin panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginPanelDockSide {
    Left,
    #[default]
    Right,
}

/// Interactive canvas tool mode activated by a plugin sidebar panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginPanelToolMode {
    #[default]
    None,
    RegionSelect,
}

/// Preferred layout used by the host to render a plugin panel's action results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginResultLayout {
    #[default]
    Auto,
    KvList,
    TextBlocks,
    SplitTextPair,
    RegionOverlays,
    Log,
}

/// Precondition checked by the host before enabling or invoking a plugin action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginActionTargetRequirement {
    #[default]
    None,
    ActiveFile,
    RegularFile,
    Selection,
    ActiveDocument,
}

/// Behavior executed when activating a quick action or context menu item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginActionTrigger {
    TogglePanel {
        #[serde(default)]
        panel_id: String,
    },
    RunAction {
        #[serde(default)]
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hook: Option<String>,
    },
    OpenActionDialog {
        #[serde(default)]
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm_label: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        param_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hook: Option<String>,
    },
    OpenSettings,
}

/// Action button rendered inside a declarative plugin sidebar panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginPanelActionSpec {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub requires_target: PluginActionTargetRequirement,
}

/// Optional manifest-declared UI labels and overlay parameter bindings for a region-tool panel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginRegionLabelsSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regions_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_primary_overlay_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_secondary_overlay_param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_text_param: Option<String>,
}

/// Declarative sidebar panel contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginSidebarPanelSpec {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub apps: Vec<PluginTargetApp>,
    #[serde(default)]
    pub dock_side: PluginPanelDockSide,
    #[serde(default)]
    pub default_open: bool,
    #[serde(default)]
    pub has_options: bool,
    #[serde(default)]
    pub tool_mode: PluginPanelToolMode,
    #[serde(default)]
    pub result_layout: PluginResultLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_labels: Option<PluginRegionLabelsSpec>,
    #[serde(default)]
    pub param_keys: Vec<String>,
    #[serde(default)]
    pub actions: Vec<PluginPanelActionSpec>,
}

/// Declarative quick action button contributed to host toolbars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginQuickActionSpec {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub apps: Vec<PluginTargetApp>,
    #[serde(default)]
    pub default_visible: bool,
    pub trigger: PluginActionTrigger,
    #[serde(default)]
    pub requires_target: PluginActionTargetRequirement,
}

/// Surface target where a plugin context menu item can appear.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginContextTarget {
    ViewerCanvas,
    ManagerFile,
    ManagerImage,
    ManagerFolder,
    ManagerMultiSelection,
    EditorCanvas,
    EditorLayer,
}

/// Placement of a plugin context-menu action inside the host context menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginContextPlacement {
    /// Placed directly in the context menu's dedicated plugin quick-action section.
    QuickAction,
    /// Placed inside the context menu's `Plugins` submenu (default).
    #[default]
    PluginsSubmenu,
}

/// Declarative context menu entry contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginContextMenuSpec {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub apps: Vec<PluginTargetApp>,
    #[serde(default)]
    pub targets: Vec<PluginContextTarget>,
    #[serde(default)]
    pub placement: PluginContextPlacement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submenu: Option<String>,
    pub trigger: PluginActionTrigger,
    #[serde(default)]
    pub requires_target: PluginActionTargetRequirement,
}

/// Host options/workspace menu surface where a plugin options item can appear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginOptionsSurface {
    WorkspaceMenu,
    ReaderOptions,
    ActionsMenu,
    PanelOptions { panel_id: String },
}

/// Action kind performed by a plugin options menu item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginOptionsMenuKind {
    ToggleParam {
        param_key: String,
    },
    SelectParam {
        param_key: String,
        value: serde_json::Value,
    },
    TogglePanel {
        panel_id: String,
    },
    RunAction {
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hook: Option<String>,
    },
    OpenActionDialog {
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm_label: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        param_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hook: Option<String>,
    },
    OpenPluginSettings,
}

/// Declarative options/workspace menu entry contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginOptionsMenuSpec {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub apps: Vec<PluginTargetApp>,
    #[serde(default)]
    pub surfaces: Vec<PluginOptionsSurface>,
    pub kind: PluginOptionsMenuKind,
    #[serde(default)]
    pub separator_before: bool,
    #[serde(default)]
    pub danger: bool,
}

/// Declarative UI extensions declared in `plugin.json` (`contributions`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginContributions {
    pub sidebar_panels: Vec<PluginSidebarPanelSpec>,
    pub quick_actions: Vec<PluginQuickActionSpec>,
    pub context_menus: Vec<PluginContextMenuSpec>,
    pub options_menus: Vec<PluginOptionsMenuSpec>,
}

/// `plugin.json` manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_api_version")]
    pub api_version: String,
    pub entrypoint: String,
    #[serde(default)]
    pub apps: Vec<PluginTargetApp>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub operations: Vec<RegionOperation>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
    #[serde(default)]
    pub params: Vec<PluginParamSpec>,
    #[serde(default)]
    pub models: Vec<PluginModelSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_packages: Vec<String>,
    #[serde(default)]
    pub contributions: PluginContributions,
    #[serde(default)]
    pub app_profiles: BTreeMap<PluginTargetApp, PluginAppProfile>,
    #[serde(default)]
    pub runtime: PluginRuntime,
    #[serde(default)]
    pub model_runtime: PluginModelRuntime,
    #[serde(default)]
    pub network_required: bool,
    #[serde(default)]
    pub memory_hint_mib: u32,
}

fn default_api_version() -> String {
    PLUGIN_API_VERSION.to_owned()
}

// ---------------------------------------------------------------------------
// Region snapshot & geometry
// ---------------------------------------------------------------------------

/// Where a snapshot came from, for diagnostics and result correlation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RegionSnapshotSource {
    pub document_id: String,
    #[serde(default)]
    pub page_index: usize,
    #[serde(default)]
    pub orientation_applied: bool,
}

/// Normalized raster crop handed to a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RegionSnapshotDescriptor {
    pub path: PathBuf,
    pub format: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub checksum: Option<String>,
    #[serde(default)]
    pub source: Option<RegionSnapshotSource>,
}

/// Normalized source coordinates (`0.0..=1.0` of the page).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Canvas/display coordinates in points.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CanvasRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Per-page geometry for dual/vertical layouts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RegionPageGeometry {
    pub page_index: usize,
    pub source: SourceRect,
    pub display: CanvasRect,
}

/// Region geometry passed alongside a snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RegionGeometry {
    pub source: SourceRect,
    pub display: CanvasRect,
    /// Host layout hint: `single`, `dual_ltr`, `dual_rtl`, `vertical`.
    #[serde(default)]
    pub layout: String,
    #[serde(default)]
    pub page_rects: Vec<RegionPageGeometry>,
}

// ---------------------------------------------------------------------------
// OCR & translation results
// ---------------------------------------------------------------------------

/// One OCR text block in normalized source coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OcrBlock {
    pub rect: SourceRect,
    pub text: String,
    #[serde(default = "default_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub language: Option<String>,
}

const fn default_confidence() -> f32 {
    1.0
}

/// One translated segment associated with an OCR block index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranslationSegment {
    pub block_index: usize,
    pub source_text: String,
    pub translated_text: String,
    #[serde(default)]
    pub source_language: String,
    #[serde(default)]
    pub target_language: String,
}

/// Complete region job result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct RegionJobResult {
    #[serde(default)]
    pub operation: RegionOperation,
    #[serde(default)]
    pub ocr_blocks: Vec<OcrBlock>,
    #[serde(default)]
    pub translations: Vec<TranslationSegment>,
    #[serde(default)]
    pub source_language: Option<String>,
    #[serde(default)]
    pub target_language: Option<String>,
}

/// Progress event emitted by a running plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobProgress {
    #[serde(default)]
    pub percent: f32,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub message: String,
}

// ---------------------------------------------------------------------------
// Generic action context & result payloads
// ---------------------------------------------------------------------------

/// Active document or canvas metadata passed when `CAP_DOCUMENT_META` is granted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginDocumentMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_layer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_count: Option<usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Host execution context passed in [`PluginRequest::InvokeAction`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginActionContext {
    #[serde(default)]
    pub file_paths: Vec<PathBuf>,
    #[serde(default)]
    pub selection_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_meta: Option<PluginDocumentMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<RegionSnapshotDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<RegionGeometry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<RegionOperation>,
}

/// Visual tone for an inline notice returned by a plugin action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginNoticeTone {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// Inline status banner returned by a plugin action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginActionNotice {
    pub message: String,
    #[serde(default)]
    pub tone: PluginNoticeTone,
}

/// One key/value row inside a [`PluginInspectorSection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginInspectorRow {
    pub key: String,
    pub value: String,
}

/// Titled key/value inspector section returned by a plugin action.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginInspectorSection {
    pub title: String,
    pub rows: Vec<PluginInspectorRow>,
}

/// Copyable text block returned by a plugin action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginTextBlock {
    pub title: String,
    pub text: String,
    #[serde(default = "default_true")]
    pub copyable: bool,
}

/// Optional preview image produced on disk by a plugin action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginPreviewImage {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Generic result payload returned in [`PluginEvent::ActionResult`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginActionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<PluginActionNotice>,
    #[serde(default)]
    pub inspector_sections: Vec<PluginInspectorSection>,
    #[serde(default)]
    pub text_blocks: Vec<PluginTextBlock>,
    #[serde(default)]
    pub open_paths: Vec<PathBuf>,
    #[serde(default)]
    pub import_layer_paths: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<PluginPreviewImage>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub param_patches: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_result: Option<RegionJobResult>,
    #[serde(default)]
    pub clear_regions: bool,
    /// Request the host app to reload the currently active file from disk (e.g. after in-place save).
    #[serde(default)]
    pub reload_active_file: bool,
    /// Request the host app to immediately open the first path in `open_paths` (e.g. after Save Alongside).
    #[serde(default)]
    pub auto_open_output: bool,
}

// ---------------------------------------------------------------------------
// NDJSON messages
// ---------------------------------------------------------------------------

const fn default_schema_version() -> u32 {
    PLUGIN_SCHEMA_VERSION
}

/// Host → plugin request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginRequest {
    Run {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        hook: String,
        operation: RegionOperation,
        #[serde(default)]
        granted_capabilities: Vec<String>,
        #[serde(default)]
        params: serde_json::Value,
        snapshot: Box<RegionSnapshotDescriptor>,
        geometry: Box<RegionGeometry>,
    },
    InvokeAction {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        hook: String,
        app: PluginTargetApp,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panel_id: Option<String>,
        #[serde(default)]
        granted_capabilities: Vec<String>,
        #[serde(default)]
        params: serde_json::Value,
        #[serde(default)]
        context: Box<PluginActionContext>,
    },
    Cancel {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
    },
    Warmup {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panel_id: Option<String>,
        #[serde(default)]
        granted_capabilities: Vec<String>,
        #[serde(default)]
        params: serde_json::Value,
    },
    Unload {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        #[serde(default)]
        model_ids: Vec<String>,
    },
}

impl PluginRequest {
    pub fn job_id(&self) -> &str {
        match self {
            Self::Run { job_id, .. }
            | Self::InvokeAction { job_id, .. }
            | Self::Cancel { job_id, .. }
            | Self::Warmup { job_id, .. }
            | Self::Unload { job_id, .. } => job_id,
        }
    }
}

/// Plugin → host event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginEvent {
    Progress {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        progress: JobProgress,
    },
    Result {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        result: RegionJobResult,
    },
    ActionResult {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        result: Box<PluginActionResult>,
    },
    Error {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
        code: String,
        message: String,
    },
}

impl PluginEvent {
    pub fn job_id(&self) -> &str {
        match self {
            Self::Progress { job_id, .. }
            | Self::Result { job_id, .. }
            | Self::ActionResult { job_id, .. }
            | Self::Error { job_id, .. } => job_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> RegionSnapshotDescriptor {
        RegionSnapshotDescriptor {
            path: PathBuf::from("/tmp/photon-region-job/region.png"),
            format: "png".to_owned(),
            width: 1280,
            height: 720,
            checksum: Some("sha256:abc".to_owned()),
            source: Some(RegionSnapshotSource {
                document_id: "file:/tmp/page.cbz#3".to_owned(),
                page_index: 3,
                orientation_applied: true,
            }),
        }
    }

    fn sample_geometry() -> RegionGeometry {
        RegionGeometry {
            source: SourceRect {
                x: 0.1,
                y: 0.2,
                width: 0.3,
                height: 0.4,
            },
            display: CanvasRect {
                x: 10.0,
                y: 20.0,
                width: 300.0,
                height: 200.0,
            },
            layout: "single".to_owned(),
            page_rects: Vec::new(),
        }
    }

    #[test]
    fn capability_ids_are_unique_and_namespaced() {
        let mut seen = std::collections::BTreeSet::new();
        for cap in KNOWN_CAPABILITIES {
            assert!(cap.starts_with("photon.cap."), "bad capability {cap}");
            assert!(cap.ends_with(".v1"), "capability must be versioned: {cap}");
            assert!(seen.insert(*cap), "duplicate capability {cap}");
        }
    }

    #[test]
    fn manifest_defaults_keep_phase_one_compatibility() {
        let raw = r#"{
            "id": "org.example.info",
            "name": "Info",
            "version": "0.1.0",
            "entrypoint": "./run-plugin"
        }"#;
        let manifest: PluginManifest = serde_json::from_str(raw).expect("manifest");
        assert_eq!(manifest.api_version, PLUGIN_API_VERSION);
        assert!(manifest.hooks.is_empty());
        assert!(manifest.operations.is_empty());
        assert_eq!(manifest.runtime, PluginRuntime::default());
        assert_eq!(manifest.model_runtime, PluginModelRuntime::Local);
        assert!(!manifest.network_required);
    }

    #[test]
    fn region_request_round_trips_with_schema_version() {
        let req = PluginRequest::Run {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "job-1".to_owned(),
            hook: HOOK_IMAGE_REGION_ACTION.to_owned(),
            operation: RegionOperation::OcrTranslate,
            granted_capabilities: vec![CAP_REGION_SNAPSHOT.to_owned()],
            params: serde_json::json!({"target_language": "vi"}),
            snapshot: Box::new(sample_snapshot()),
            geometry: Box::new(sample_geometry()),
        };
        let encoded = serde_json::to_string(&req).expect("encode");
        let decoded: PluginRequest = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, req);
        assert_eq!(decoded.job_id(), "job-1");
    }

    #[test]
    fn cancel_and_error_events_round_trip() {
        let cancel = PluginRequest::Cancel {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "job-2".to_owned(),
        };
        let encoded = serde_json::to_string(&cancel).expect("cancel encode");
        assert_eq!(
            serde_json::from_str::<PluginRequest>(&encoded).expect("cancel decode"),
            cancel
        );

        let error = PluginEvent::Error {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "job-2".to_owned(),
            code: "decode_failed".to_owned(),
            message: "unsupported codec".to_owned(),
        };
        let encoded = serde_json::to_string(&error).expect("error encode");
        assert_eq!(
            serde_json::from_str::<PluginEvent>(&encoded).expect("error decode"),
            error
        );
    }

    #[test]
    fn region_result_preserves_block_and_translation_indices() {
        let result = RegionJobResult {
            operation: RegionOperation::OcrTranslate,
            ocr_blocks: vec![OcrBlock {
                rect: SourceRect {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 0.5,
                },
                text: "こんにちは".to_owned(),
                confidence: 0.94,
                language: Some("ja".to_owned()),
            }],
            translations: vec![TranslationSegment {
                block_index: 0,
                source_text: "こんにちは".to_owned(),
                translated_text: "Xin chào".to_owned(),
                source_language: "ja".to_owned(),
                target_language: "vi".to_owned(),
            }],
            source_language: Some("ja".to_owned()),
            target_language: Some("vi".to_owned()),
        };
        let encoded = serde_json::to_string(&result).expect("result encode");
        let decoded: RegionJobResult = serde_json::from_str(&encoded).expect("result decode");
        assert_eq!(decoded.translations[0].block_index, 0);
        assert_eq!(decoded, result);
    }

    #[test]
    fn manifest_parses_declarative_contributions_and_preserves_legacy_defaults() {
        let legacy_raw = r#"{
            "id": "org.example.legacy",
            "name": "Legacy",
            "version": "0.1.0",
            "entrypoint": "./run"
        }"#;
        let legacy: PluginManifest = serde_json::from_str(legacy_raw).unwrap();
        assert!(legacy.apps.is_empty());
        assert_eq!(legacy.contributions, PluginContributions::default());

        let rich_raw = serde_json::json!({
            "id": "org.photon.ocr-translate",
            "name": "OCR & Translate",
            "version": "1.0.0",
            "entrypoint": "./run.py",
            "apps": ["viewer", "editor"],
            "hooks": [HOOK_IMAGE_REGION_ACTION, HOOK_PHOTON_ACTION],
            "requires": [CAP_UI_SIDEBAR_PANEL, CAP_REGION_SNAPSHOT],
            "optional": [CAP_UI_QUICK_ACTION, CAP_UI_CONTEXT_MENU, CAP_UI_OPTIONS_MENU, CAP_IMPORT_LAYER],
            "contributions": {
                "sidebar_panels": [{
                    "id": "ocr_panel",
                    "title": "OCR & Translate",
                    "icon": "text",
                    "apps": ["viewer"],
                    "dock_side": "right",
                    "default_open": false,
                    "has_options": true,
                    "tool_mode": "region_select",
                    "result_layout": "region_overlays",
                    "param_keys": ["target_language"],
                    "actions": [{
                        "id": "run_ocr",
                        "label": "Run OCR",
                        "primary": true,
                        "requires_target": "active_file"
                    }]
                }],
                "quick_actions": [{
                    "id": "toggle_ocr",
                    "label": "OCR",
                    "tooltip": "Toggle OCR & Translate panel",
                    "shortcut": "Ctrl+Shift+O",
                    "icon": "text",
                    "default_visible": true,
                    "trigger": {"type": "toggle_panel", "panel_id": "ocr_panel"},
                    "requires_target": "active_file"
                }],
                "context_menus": [{
                    "id": "ctx_ocr",
                    "label": "Recognize Text",
                    "targets": ["viewer_canvas", "manager_image"],
                    "submenu": "Plugins",
                    "trigger": {"type": "run_action", "action_id": "run_ocr", "hook": HOOK_PHOTON_ACTION},
                    "requires_target": "regular_file"
                }],
                "options_menus": [{
                    "id": "opt_auto",
                    "label": "Auto Translate",
                    "surfaces": [
                        {"type": "workspace_menu"},
                        {"type": "reader_options"},
                        {"type": "panel_options", "panel_id": "ocr_panel"}
                    ],
                    "kind": {"type": "toggle_param", "param_key": "auto_translate"}
                }]
            }
        })
        .to_string();

        let rich: PluginManifest = serde_json::from_str(&rich_raw).unwrap();
        assert_eq!(
            rich.apps,
            vec![PluginTargetApp::Viewer, PluginTargetApp::Editor]
        );
        assert_eq!(rich.contributions.sidebar_panels.len(), 1);
        assert_eq!(
            rich.contributions.sidebar_panels[0].tool_mode,
            PluginPanelToolMode::RegionSelect
        );
        assert_eq!(
            rich.contributions.sidebar_panels[0].result_layout,
            PluginResultLayout::RegionOverlays
        );
        assert_eq!(rich.contributions.quick_actions.len(), 1);
        assert_eq!(rich.contributions.context_menus.len(), 1);
        assert_eq!(
            rich.contributions.context_menus[0].placement,
            PluginContextPlacement::PluginsSubmenu
        );
        assert_eq!(
            rich.contributions.context_menus[0].targets,
            vec![
                PluginContextTarget::ViewerCanvas,
                PluginContextTarget::ManagerImage
            ]
        );

        let quick_ctx: PluginContextMenuSpec = serde_json::from_str(
            r#"{
                "id": "ctx_quick",
                "label": "Quick Action",
                "placement": "quick_action",
                "trigger": { "type": "toggle_panel", "panel_id": "p" }
            }"#,
        )
        .expect("quick_action placement parses");
        assert_eq!(quick_ctx.placement, PluginContextPlacement::QuickAction);
        assert_eq!(rich.contributions.options_menus.len(), 1);
    }

    #[test]
    fn invoke_action_and_action_result_round_trip() {
        let req = PluginRequest::InvokeAction {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "act-1".to_owned(),
            hook: HOOK_MANAGER_ENTRY_ACTION.to_owned(),
            app: PluginTargetApp::Manager,
            action_id: "batch_tag".to_owned(),
            panel_id: Some("tagger".to_owned()),
            granted_capabilities: vec![
                CAP_SELECTION_PATHS.to_owned(),
                CAP_DOCUMENT_META.to_owned(),
            ],
            params: serde_json::json!({"mode": "fast"}),
            context: Box::new(PluginActionContext {
                file_paths: vec![PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.png")],
                selection_count: 2,
                document_meta: Some(PluginDocumentMeta {
                    document_id: Some("doc-1".to_owned()),
                    width: Some(1920),
                    height: Some(1080),
                    ..PluginDocumentMeta::default()
                }),
                snapshot: None,
                geometry: None,
                operation: None,
            }),
        };
        let encoded_req = serde_json::to_string(&req).unwrap();
        let decoded_req: PluginRequest = serde_json::from_str(&encoded_req).unwrap();
        assert_eq!(decoded_req, req);
        assert_eq!(decoded_req.job_id(), "act-1");

        let ev = PluginEvent::ActionResult {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "act-1".to_owned(),
            result: Box::new(PluginActionResult {
                notice: Some(PluginActionNotice {
                    message: "Tagged 2 files".to_owned(),
                    tone: PluginNoticeTone::Success,
                }),
                inspector_sections: vec![PluginInspectorSection {
                    title: "Summary".to_owned(),
                    rows: vec![PluginInspectorRow {
                        key: "Count".to_owned(),
                        value: "2".to_owned(),
                    }],
                }],
                text_blocks: vec![PluginTextBlock {
                    title: "Log".to_owned(),
                    text: "a.png\nb.png".to_owned(),
                    copyable: true,
                }],
                open_paths: vec![PathBuf::from("/tmp/out.png")],
                import_layer_paths: vec![PathBuf::from("/tmp/layer.png")],
                preview_image: Some(PluginPreviewImage {
                    path: PathBuf::from("/tmp/preview.png"),
                    width: Some(256),
                    height: Some(256),
                    label: Some("Mask".to_owned()),
                }),
                param_patches: BTreeMap::from([("last_run".to_owned(), serde_json::json!("ok"))]),
                region_result: None,
                clear_regions: false,
                reload_active_file: true,
                auto_open_output: false,
            }),
        };
        let encoded_ev = serde_json::to_string(&ev).unwrap();
        let decoded_ev: PluginEvent = serde_json::from_str(&encoded_ev).unwrap();
        assert_eq!(decoded_ev, ev);
        assert_eq!(decoded_ev.job_id(), "act-1");
    }

    #[test]
    fn warmup_unload_and_app_profiles_round_trip() {
        let warmup = PluginRequest::Warmup {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "warm-1".to_owned(),
            panel_id: Some("ocr_translate".to_owned()),
            granted_capabilities: vec![CAP_FILE_PATH.to_owned()],
            params: serde_json::json!({"ocr_model": "manga_ocr"}),
        };
        let decoded_warm: PluginRequest =
            serde_json::from_str(&serde_json::to_string(&warmup).unwrap()).unwrap();
        assert_eq!(decoded_warm, warmup);
        assert_eq!(decoded_warm.job_id(), "warm-1");

        let unload = PluginRequest::Unload {
            schema_version: PLUGIN_SCHEMA_VERSION,
            job_id: "unload-1".to_owned(),
            model_ids: vec!["manga_ocr".to_owned()],
        };
        let decoded_unload: PluginRequest =
            serde_json::from_str(&serde_json::to_string(&unload).unwrap()).unwrap();
        assert_eq!(decoded_unload, unload);
        assert_eq!(decoded_unload.job_id(), "unload-1");

        let manifest: PluginManifest = serde_json::from_str(
            r#"{
                "id": "photon.rembg",
                "name": "Remove Background",
                "version": "0.1.0",
                "entrypoint": "./run-plugin",
                "apps": ["viewer", "manager", "editor"],
                "app_profiles": {
                    "viewer": {
                        "hooks": ["viewer.image_action"],
                        "requires": ["photon.cap.file_path.v1"],
                        "default_params": {"output_mode": "preview"}
                    },
                    "editor": {
                        "hooks": ["editor.document_action.v1"],
                        "requires": ["photon.cap.import_layer.v1"],
                        "default_params": {"output_mode": "import_layer"}
                    }
                }
            }"#,
        )
        .unwrap();
        assert_eq!(manifest.app_profiles.len(), 2);
        assert_eq!(
            manifest.app_profiles[&PluginTargetApp::Editor].requires,
            vec![CAP_IMPORT_LAYER.to_owned()]
        );
    }
}
