//! Generalized plugin host DTOs for Photon Viewer (`L3 protocol`).
//!
//! Zero GUI, zero image decoder, zero runtime dependencies — shared across
//! `viewer-core`, `viewer-host`, `viewer-headless`, `viewer-cli`, and `viewer-gui`.

use std::collections::BTreeMap;

use fw_protocol::QuickSlotToken;
use fw_protocol::plugin::{
    CAP_DOCUMENT_META, CAP_FILE_PATH, CAP_INSPECTOR_KV, CAP_LANGUAGE_METADATA, CAP_OCR_BLOCKS,
    CAP_OPEN_OUTPUT, CAP_PROGRESS_CANCEL, CAP_REGION_GEOMETRY, CAP_REGION_OVERLAY,
    CAP_REGION_SNAPSHOT, CAP_TRANSLATION, CAP_UI_CONTEXT_MENU, CAP_UI_OPTIONS_MENU,
    CAP_UI_QUICK_ACTION, CAP_UI_SIDEBAR_PANEL, HOOK_IMAGE_ACTION, HOOK_IMAGE_REGION_ACTION,
    HOOK_PHOTON_ACTION, PluginActionNotice, PluginAvailability, PluginContributions,
    PluginInspectorSection, PluginModelSpec, PluginParamSpec, PluginPreviewImage,
    PluginSidebarPanelSpec, PluginTargetApp, PluginTextBlock, RegionGeometry, RegionJobResult,
    RegionSnapshotDescriptor, RegionSnapshotSource,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Every capability the Viewer host is willing to grant to a plugin.
pub const VIEWER_HOST_CAPABILITIES: &[&str] = &[
    CAP_FILE_PATH,
    CAP_PROGRESS_CANCEL,
    CAP_OPEN_OUTPUT,
    CAP_INSPECTOR_KV,
    CAP_REGION_SNAPSHOT,
    CAP_REGION_GEOMETRY,
    CAP_OCR_BLOCKS,
    CAP_TRANSLATION,
    CAP_LANGUAGE_METADATA,
    CAP_REGION_OVERLAY,
    CAP_DOCUMENT_META,
    CAP_UI_SIDEBAR_PANEL,
    CAP_UI_QUICK_ACTION,
    CAP_UI_CONTEXT_MENU,
    CAP_UI_OPTIONS_MENU,
];

/// Well-known hooks exported for adapter code that must not re-declare strings.
pub const VIEWER_PLUGIN_HOOKS: &[&str] = &[
    HOOK_PHOTON_ACTION,
    HOOK_IMAGE_ACTION,
    HOOK_IMAGE_REGION_ACTION,
];

/// Maximum pixel edge of a region snapshot (long side), keeps memory bounded.
pub const MAX_SNAPSHOT_EDGE: u32 = 8192;
/// Maximum RGBA8 bytes for one region snapshot (`64 MiB`).
pub const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;
/// Ignore drag selections smaller than this (canvas points).
pub const MIN_REGION_EDGE_PT: f32 = 24.0;
/// Preview is only resubmitted once the region moved by more than this many points.
pub const PREVIEW_MOVE_EPSILON_PT: f32 = 8.0;
/// Debounce delay before submitting a preview job.
pub const PREVIEW_DEBOUNCE_MS: u64 = 180;

/// Format the unique contribution ID `"plugin:<plugin_id>:<contrib_id>"`.
pub fn plugin_contrib_id(plugin_id: &str, contrib_id: &str) -> String {
    QuickSlotToken::format_id(plugin_id, contrib_id)
}

/// Canvas region tool state machine (`Inactive` keeps all legacy pan/zoom input untouched).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RegionToolState {
    #[default]
    Inactive,
    Armed {
        panel_unique_id: String,
    },
    Dragging {
        panel_unique_id: String,
        start_x: f32,
        start_y: f32,
        current_x: f32,
        current_y: f32,
    },
    Pending {
        panel_unique_id: String,
        job_id: String,
    },
    ShowingResult {
        panel_unique_id: String,
        job_id: String,
    },
    Error {
        panel_unique_id: String,
        message: String,
    },
}

impl RegionToolState {
    pub fn is_inactive(&self) -> bool {
        matches!(self, Self::Inactive)
    }

    pub fn is_capturing(&self) -> bool {
        matches!(self, Self::Armed { .. } | Self::Dragging { .. })
    }

    pub fn panel_unique_id(&self) -> Option<&str> {
        match self {
            Self::Inactive => None,
            Self::Armed {
                panel_unique_id, ..
            }
            | Self::Dragging {
                panel_unique_id, ..
            }
            | Self::Pending {
                panel_unique_id, ..
            }
            | Self::ShowingResult {
                panel_unique_id, ..
            }
            | Self::Error {
                panel_unique_id, ..
            } => Some(panel_unique_id.as_str()),
        }
    }
}

/// Lifecycle of one plugin job, surfaced identically to GUI, CLI, and MCP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginJobStatus {
    Queued,
    Running {
        stage: String,
        #[serde(default)]
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        percent: Option<f32>,
    },
    Done,
    Cancelled,
    Failed {
        code: String,
        message: String,
    },
}

/// One persisted/committed region overlay entry synchronized between canvas and plugin panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginRegionEntry {
    pub region_id: String,
    /// Normalized source rect `[0.0..=1.0]`.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default = "default_entry_visible")]
    pub visible: bool,
    #[serde(default = "default_entry_status")]
    pub status: PluginJobStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<RegionJobResult>,
}

fn default_entry_visible() -> bool {
    true
}

fn default_entry_status() -> PluginJobStatus {
    PluginJobStatus::Done
}

/// Per-panel runtime state maintained in `ViewerState::plugin_panels` (keyed by `unique_id`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ViewerPluginPanelState {
    pub unique_id: String,
    pub plugin_id: String,
    pub panel_id: String,
    pub pointer_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_job: Option<PluginJobStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<PluginActionNotice>,
    #[serde(default)]
    pub kv_sections: Vec<PluginInspectorSection>,
    #[serde(default)]
    pub text_blocks: Vec<PluginTextBlock>,
    #[serde(default)]
    pub open_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<PluginPreviewImage>,
    #[serde(default)]
    pub regions: Vec<PluginRegionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_region_id: Option<String>,
}

/// Registry entry projected for CLI, MCP, and GUI (without GUI crate deps).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub available: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub missing_capabilities: Vec<String>,
    #[serde(default)]
    pub apps: Vec<PluginTargetApp>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub params: Vec<PluginParamSpec>,
    #[serde(default)]
    pub models: Vec<PluginModelSpec>,
    #[serde(default)]
    pub contributions: PluginContributions,
    #[serde(default)]
    pub granted_capabilities: Vec<String>,
    #[serde(default)]
    pub user_params: BTreeMap<String, serde_json::Value>,
}

impl ViewerPluginSummary {
    pub fn supports_app(&self, app: PluginTargetApp) -> bool {
        self.apps.is_empty() || self.apps.contains(&app)
    }

    pub fn supports_hook(&self, hook: &str) -> bool {
        self.hooks.iter().any(|candidate| candidate == hook)
    }

    pub fn effective_params(&self) -> BTreeMap<String, serde_json::Value> {
        let mut out = BTreeMap::new();
        for p in &self.params {
            if let Some(def) = &p.default {
                out.insert(p.key.clone(), def.clone());
            }
        }
        for (k, v) in &self.user_params {
            if self.params.iter().any(|p| p.key == *k) {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }

    pub fn param_bool(&self, key: &str, default: bool) -> bool {
        self.user_params
            .get(key)
            .or_else(|| {
                self.params
                    .iter()
                    .find(|p| p.key == key)
                    .and_then(|p| p.default.as_ref())
            })
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(default)
    }
}

/// Why a manifest was rejected during discovery (surfaced, never swallowed silently).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerRejectedPlugin {
    pub manifest_path: String,
    pub code: String,
    pub message: String,
}

/// Latest discovery snapshot returned by `PluginList`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPluginCatalog {
    #[serde(default)]
    pub plugins: Vec<ViewerPluginSummary>,
    #[serde(default)]
    pub rejected: Vec<ViewerRejectedPlugin>,
    #[serde(default)]
    pub search_dirs: Vec<String>,
}

impl ViewerPluginCatalog {
    pub fn find(&self, id: &str) -> Option<&ViewerPluginSummary> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    pub fn available_plugins(&self) -> impl Iterator<Item = &ViewerPluginSummary> {
        self.plugins
            .iter()
            .filter(|p| p.available && p.enabled && p.supports_app(PluginTargetApp::Viewer))
    }

    pub fn find_panel(
        &self,
        unique_id: &str,
    ) -> Option<(&ViewerPluginSummary, &PluginSidebarPanelSpec)> {
        for plugin in self.available_plugins() {
            if !plugin
                .granted_capabilities
                .iter()
                .any(|c| c == CAP_UI_SIDEBAR_PANEL)
            {
                continue;
            }
            for spec in &plugin.contributions.sidebar_panels {
                let app_ok = if !spec.apps.is_empty() {
                    spec.apps.contains(&PluginTargetApp::Viewer)
                } else {
                    plugin.supports_app(PluginTargetApp::Viewer)
                };
                if app_ok && plugin_contrib_id(&plugin.id, &spec.id) == unique_id {
                    return Some((plugin, spec));
                }
            }
        }
        None
    }
}

/// Normalized source rectangle + optional display geometry for a region plugin action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerRegionSelection {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default = "default_layout")]
    pub layout: String,
    #[serde(default)]
    pub canvas_x: f32,
    #[serde(default)]
    pub canvas_y: f32,
    #[serde(default)]
    pub canvas_width: f32,
    #[serde(default)]
    pub canvas_height: f32,
}

fn default_layout() -> String {
    "single".to_owned()
}

impl ViewerRegionSelection {
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        out.x = out.x.clamp(0.0, 1.0);
        out.y = out.y.clamp(0.0, 1.0);
        out.width = out.width.clamp(0.0, 1.0 - out.x);
        out.height = out.height.clamp(0.0, 1.0 - out.y);
        out
    }

    pub fn is_degenerate(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
}

/// Generic request to invoke any Viewer plugin action (whole-image, panel action, or region selection).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPluginActionRequest {
    pub plugin_id: String,
    pub action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel_id: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<ViewerRegionSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_region_id: Option<String>,
    #[serde(default)]
    pub preview: bool,
}

impl ViewerPluginActionRequest {
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        out.region = out.region.as_ref().map(ViewerRegionSelection::sanitized);
        out
    }
}

/// Journal-safe description of a plugin action invocation (never holds pixel data or secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginActionJournalEntry {
    pub plugin_id: String,
    pub action_id: String,
    pub hook: String,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rect: Option<[f32; 4]>,
    pub layout: String,
    pub document_id: String,
    pub page_index: usize,
    pub content_generation: u64,
    pub virtual_entry: bool,
}

impl PluginActionJournalEntry {
    /// Deterministic descriptor-only FNV-1a 64 checksum for the journal `detail` column.
    pub fn checksum(&self) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |part: &str| {
            for byte in part.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x1000_0000_01b3);
            }
            hash ^= 0xff;
            hash = hash.wrapping_mul(0x1000_0000_01b3);
        };
        feed(&self.plugin_id);
        feed(&self.action_id);
        feed(&self.hook);
        feed(&self.layout);
        feed(&self.document_id);
        feed(&self.page_index.to_string());
        if let Some(rect) = self.source_rect {
            for v in rect {
                feed(&format!("{v:.5}"));
            }
        }
        format!("fnv1a64:{hash:016x}")
    }

    pub fn from_request(
        request: &ViewerPluginActionRequest,
        hook: &str,
        document_id: &str,
        page_index: usize,
        content_generation: u64,
        virtual_entry: bool,
    ) -> Self {
        let clean = request.sanitized();
        let (source_rect, layout) = match clean.region {
            Some(r) => (Some([r.x, r.y, r.width, r.height]), r.layout),
            None => (None, "whole".to_owned()),
        };
        Self {
            plugin_id: clean.plugin_id,
            action_id: clean.action_id,
            hook: hook.to_owned(),
            params: clean.params,
            source_rect,
            layout,
            document_id: document_id.to_owned(),
            page_index,
            content_generation,
            virtual_entry,
        }
    }
}

/// Materials assembled by `ViewerCore` before spawning a plugin action job.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginActionMaterials {
    pub request: ViewerPluginActionRequest,
    pub document_id: String,
    pub title: Option<String>,
    pub format: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub page_index: usize,
    pub page_count: usize,
    pub orientation_applied: bool,
    pub virtual_entry: bool,
}

impl PluginActionMaterials {
    pub fn geometry(&self) -> Option<RegionGeometry> {
        self.request.region.as_ref().map(|r| RegionGeometry {
            source: fw_protocol::plugin::SourceRect {
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
            },
            display: fw_protocol::plugin::CanvasRect {
                x: r.canvas_x,
                y: r.canvas_y,
                width: r.canvas_width,
                height: r.canvas_height,
            },
            layout: r.layout.clone(),
            page_rects: Vec::new(),
        })
    }

    pub fn snapshot(&self, mut descriptor: RegionSnapshotDescriptor) -> RegionSnapshotDescriptor {
        descriptor.source = Some(RegionSnapshotSource {
            document_id: self.document_id.clone(),
            page_index: self.page_index,
            orientation_applied: self.orientation_applied,
        });
        descriptor
    }
}

/// Plugin availability projected into a plain bool + missing list.
pub fn summarize_availability(availability: &PluginAvailability) -> (bool, Vec<String>) {
    match availability {
        PluginAvailability::Available => (true, Vec::new()),
        PluginAvailability::Incompatible { missing } => (false, missing.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_selection_sanitization_clamps_into_unit_square() {
        let sel = ViewerRegionSelection {
            x: 0.8,
            y: 0.9,
            width: 0.9,
            height: 0.9,
            layout: "single".to_owned(),
            canvas_x: 0.0,
            canvas_y: 0.0,
            canvas_width: 0.0,
            canvas_height: 0.0,
        };
        let clean = sel.sanitized();
        assert!((clean.x - 0.8).abs() < 1e-6);
        assert!((clean.width - 0.2).abs() < 1e-6);
        assert!((clean.height - 0.1).abs() < 1e-6);
        assert!(!clean.is_degenerate());

        let mut empty = sel;
        empty.width = 0.0;
        assert!(empty.sanitized().is_degenerate());
    }

    #[test]
    fn tool_state_machine_captures_only_when_armed_or_dragging() {
        assert!(RegionToolState::Inactive.is_inactive());
        assert!(!RegionToolState::Inactive.is_capturing());
        let uid = "plugin:org.test.p:panel".to_owned();
        assert!(
            RegionToolState::Armed {
                panel_unique_id: uid.clone()
            }
            .is_capturing()
        );
        assert!(
            RegionToolState::Dragging {
                panel_unique_id: uid.clone(),
                start_x: 0.0,
                start_y: 0.0,
                current_x: 1.0,
                current_y: 1.0,
            }
            .is_capturing()
        );
        assert!(
            !RegionToolState::Pending {
                panel_unique_id: uid,
                job_id: "j".to_owned()
            }
            .is_capturing()
        );
    }

    #[test]
    fn catalog_find_panel_filters_viewer_capability_and_app() {
        let mut catalog = ViewerPluginCatalog::default();
        catalog.plugins.push(ViewerPluginSummary {
            id: "org.test.viewer-only".to_owned(),
            name: "Viewer Plugin".to_owned(),
            version: "0.1.0".to_owned(),
            description: String::new(),
            available: true,
            enabled: true,
            missing_capabilities: Vec::new(),
            apps: vec![PluginTargetApp::Viewer],
            hooks: vec![HOOK_PHOTON_ACTION.to_owned()],
            params: Vec::new(),
            models: Vec::new(),
            contributions: PluginContributions {
                sidebar_panels: vec![PluginSidebarPanelSpec {
                    id: "main".to_owned(),
                    title: "Main".to_owned(),
                    icon: None,
                    apps: Vec::new(),
                    dock_side: Default::default(),
                    default_open: false,
                    has_options: false,
                    tool_mode: fw_protocol::plugin::PluginPanelToolMode::RegionSelect,
                    result_layout: Default::default(),
                    region_action_id: None,
                    region_labels: None,
                    param_keys: Vec::new(),
                    actions: Vec::new(),
                }],
                ..Default::default()
            },
            granted_capabilities: vec![CAP_UI_SIDEBAR_PANEL.to_owned()],
            user_params: BTreeMap::new(),
        });
        assert!(
            catalog
                .find_panel("plugin:org.test.viewer-only:main")
                .is_some()
        );
        assert!(catalog.find_panel("plugin:other:main").is_none());
    }

    #[test]
    fn summaries_are_schema_derivable_and_absent_at_boot() {
        let catalog = ViewerPluginCatalog::default();
        assert!(catalog.plugins.is_empty());
        assert!(catalog.rejected.is_empty());
        let schema = schemars::schema_for!(ViewerPluginCatalog);
        assert!(schema.get("properties").is_some());
    }
}
