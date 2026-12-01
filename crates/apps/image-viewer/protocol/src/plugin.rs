//! Phase 1 plugin engine host state for Photon Viewer.
//!
//! This module is a domain adapter over `fw_protocol::plugin` + `fw_shell::plugin`.
//! It is strictly additive: nothing here runs at boot. The plugin registry stays
//! [`Option::None`] until a listing command runs, and no process is spawned until a
//! job is explicitly started (Phase F1/F2).
//!
//! No GUI, no image decoder, no runtime — `viewer-protocol` shares these types with
//! `viewer-cli` (which must stay decoder-free), so they are plain `serde` data.

use std::collections::BTreeMap;

use fw_protocol::plugin::{
    CAP_FILE_PATH, CAP_INSPECTOR_KV, CAP_OPEN_OUTPUT, CAP_PROGRESS_CANCEL, CAP_REGION_GEOMETRY,
    CAP_REGION_SNAPSHOT, HOOK_IMAGE_ACTION, HOOK_IMAGE_REGION_ACTION, PluginAvailability,
    RegionGeometry, RegionOperation, RegionSnapshotDescriptor, RegionSnapshotSource,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Every capability the Viewer host is willing to grant to a plugin.
///
/// `region_snapshot`/`region_geometry`/`progress_cancel` cover OCR & Translate;
/// `file_path`/`inspector_kv`/`open_output` cover whole-image actions.
pub const VIEWER_HOST_CAPABILITIES: &[&str] = &[
    CAP_FILE_PATH,
    CAP_PROGRESS_CANCEL,
    CAP_OPEN_OUTPUT,
    CAP_INSPECTOR_KV,
    CAP_REGION_SNAPSHOT,
    CAP_REGION_GEOMETRY,
];

/// Viewer-side operations supported by [`RegionToolState`].
pub use fw_protocol::plugin::RegionOperation as ViewerRegionOperation;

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

/// Plugin modes exposed in the Viewer sidebar (Radio: 3 cohesive options).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegionToolKind {
    #[default]
    Ocr,
    Translate,
    Both,
}

impl RegionToolKind {
    pub fn operation(self) -> RegionOperation {
        match self {
            Self::Ocr => RegionOperation::Ocr,
            Self::Translate => RegionOperation::Translate,
            Self::Both => RegionOperation::OcrTranslate,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ocr => "OCR",
            Self::Translate => "Translate",
            Self::Both => "OCR + Translate",
        }
    }
}

/// Region tool state machine (`Inactive` keeps all legacy pan/zoom input untouched).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RegionToolState {
    #[default]
    Inactive,
    Armed {
        tool: RegionToolKind,
    },
    Dragging {
        tool: RegionToolKind,
        start_x: f32,
        start_y: f32,
        current_x: f32,
        current_y: f32,
    },
    Pending {
        tool: RegionToolKind,
        job_id: String,
    },
    ShowingResult {
        job_id: String,
    },
    Error {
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
}

/// Lifecycle of one plugin job, surfaced to GUI/CLI/MCP identically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RegionJobStatus {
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

/// One OCR block projected for overlay + sidebar (normalized source coordinates).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerOcrBlock {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// One translated segment keyed by OCR block index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerTranslation {
    pub block_index: usize,
    pub source_text: String,
    pub translated_text: String,
    #[serde(default)]
    pub source_language: String,
    #[serde(default)]
    pub target_language: String,
}

/// Completed region result projected into Viewer state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerRegionResult {
    pub job_id: String,
    pub region_id: String,
    pub operation: RegionOperation,
    #[serde(default)]
    pub ocr_blocks: Vec<ViewerOcrBlock>,
    #[serde(default)]
    pub translations: Vec<ViewerTranslation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_language: Option<String>,
}

impl Default for ViewerRegionResult {
    fn default() -> Self {
        Self {
            job_id: String::new(),
            region_id: String::new(),
            operation: RegionOperation::Ocr,
            ocr_blocks: Vec::new(),
            translations: Vec::new(),
            source_language: None,
            target_language: None,
        }
    }
}

fn default_entry_visible() -> bool {
    true
}

fn default_entry_status() -> RegionJobStatus {
    RegionJobStatus::Done
}

/// One persisted/committed OCR + Translation region card synchronized between canvas and sidebar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RegionOverlayEntry {
    pub region_id: String,
    /// Normalized source rect `[0.0..=1.0]`.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub result: ViewerRegionResult,
    #[serde(default = "default_entry_visible")]
    pub visible: bool,
    #[serde(default = "default_entry_status")]
    pub status: RegionJobStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

/// Registry entry projected for CLI/MCP/GUI listings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub available: bool,
    #[serde(default)]
    pub missing_capabilities: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub operations: Vec<RegionOperation>,
    #[serde(default)]
    pub params: Vec<ViewerPluginParam>,
    #[serde(default)]
    pub models: Vec<String>,
}

/// Declarative plugin parameter (protocol-shaped, decoder-free).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerPluginParam {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
}

/// Why a manifest was rejected during discovery (surfaced, never swallowed silently).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerRejectedPlugin {
    pub manifest_path: String,
    pub code: String,
    pub message: String,
}

impl ViewerPluginSummary {
    pub fn supports(&self, operation: RegionOperation) -> bool {
        self.available && (self.operations.is_empty() || self.operations.contains(&operation))
    }

    pub fn supports_hook(&self, hook: &str) -> bool {
        self.hooks.iter().any(|candidate| candidate == hook)
    }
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
    pub fn available_for(&self, operation: RegionOperation) -> Option<&ViewerPluginSummary> {
        self.plugins
            .iter()
            .find(|plugin| plugin.supports(operation))
    }

    pub fn find(&self, id: &str) -> Option<&ViewerPluginSummary> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }
}

/// Journal-safe description of a region job.
///
/// The journal records *this* instead of the raw [`RegionJobRequest`] pixels/paths so replay
/// can reproduce the job deterministically: the source rectangle, the operation, the
/// document/page identity, and the snapshot checksum *descriptor*. Never pixel data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RegionJobJournalEntry {
    pub operation: RegionOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
    pub source_rect: [f32; 4],
    pub layout: String,
    pub document_id: String,
    pub page_index: usize,
    /// Content generation the snapshot was captured from (stale-job guard).
    pub content_generation: u64,
    /// `true` when the snapshot was cropped from a virtual `.cbz`/`.zip`/`.pdf` entry.
    pub virtual_entry: bool,
}

impl RegionJobJournalEntry {
    /// Deterministic, dependency-free combined checksum for the journal `detail` column.
    ///
    /// Only descriptors feed the hash (operation, rectangle, document, page, plugin), so the
    /// same selection on the same page always produces the same string while no pixel byte
    /// ever leaves the core.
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
        feed(self.operation.as_str());
        feed(self.plugin_id.as_deref().unwrap_or(""));
        feed(&self.layout);
        feed(&self.document_id);
        feed(&self.page_index.to_string());
        for v in self.source_rect {
            feed(&format!("{:.5}", v));
        }
        format!("fnv1a64:{hash:016x}")
    }

    pub fn from_request(
        request: &RegionJobRequest,
        document_id: &str,
        page_index: usize,
        content_generation: u64,
        virtual_entry: bool,
    ) -> Self {
        let request = request.sanitized();
        Self {
            operation: request.operation,
            plugin_id: request.plugin_id,
            params: request.params,
            source_rect: [request.x, request.y, request.width, request.height],
            layout: request.layout,
            document_id: document_id.to_owned(),
            page_index,
            content_generation,
            virtual_entry,
        }
    }
}

/// Request to run a region plugin job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RegionJobRequest {
    pub operation: RegionOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
    /// Normalized `0..=1` source rectangle for the selection.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Host layout hint: `single` | `dual_ltr` | `dual_rtl` | `vertical`.
    #[serde(default = "default_layout")]
    pub layout: String,
    /// Display rectangle in canvas points, used by the overlay only.
    #[serde(default)]
    pub canvas_x: f32,
    #[serde(default)]
    pub canvas_y: f32,
    #[serde(default)]
    pub canvas_width: f32,
    #[serde(default)]
    pub canvas_height: f32,
    /// When true, the job is a live preview (`false` = committed full-quality job).
    #[serde(default)]
    pub preview: bool,
    /// Optional existing region id to update/retry in-place instead of appending a new region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_region_id: Option<String>,
}

fn default_layout() -> String {
    "single".to_owned()
}

impl RegionJobRequest {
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

/// Materials the core assembled for the runner, before snapshot pixels exist.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionJobMaterials {
    pub request: RegionJobRequest,
    pub document_id: String,
    pub page_index: usize,
    pub orientation_applied: bool,
    /// The page came from a virtual container entry, so the plugin must never be handed a
    /// filesystem path — only the cropped PNG snapshot.
    pub virtual_entry: bool,
}

impl RegionJobMaterials {
    pub fn geometry(&self) -> RegionGeometry {
        RegionGeometry {
            source: fw_protocol::plugin::SourceRect {
                x: self.request.x,
                y: self.request.y,
                width: self.request.width,
                height: self.request.height,
            },
            display: fw_protocol::plugin::CanvasRect {
                x: self.request.canvas_x,
                y: self.request.canvas_y,
                width: self.request.canvas_width,
                height: self.request.canvas_height,
            },
            layout: self.request.layout.clone(),
            page_rects: Vec::new(),
        }
    }

    pub fn snapshot(&self, descriptor: RegionSnapshotDescriptor) -> RegionSnapshotDescriptor {
        let mut descriptor = descriptor;
        descriptor.source = Some(RegionSnapshotSource {
            document_id: self.document_id.clone(),
            page_index: self.page_index,
            orientation_applied: self.orientation_applied,
        });
        descriptor
    }
}

/// Project a protocol result into the Viewer's decoder-free state shape.
pub fn project_region_result(
    job_id: &str,
    region_id: &str,
    result: &fw_protocol::plugin::RegionJobResult,
) -> ViewerRegionResult {
    ViewerRegionResult {
        job_id: job_id.to_owned(),
        region_id: region_id.to_owned(),
        operation: result.operation,
        ocr_blocks: result
            .ocr_blocks
            .iter()
            .map(|block| ViewerOcrBlock {
                x: block.rect.x,
                y: block.rect.y,
                width: block.rect.width,
                height: block.rect.height,
                text: block.text.clone(),
                confidence: block.confidence,
                language: block.language.clone(),
            })
            .collect(),
        translations: result
            .translations
            .iter()
            .map(|segment| ViewerTranslation {
                block_index: segment.block_index,
                source_text: segment.source_text.clone(),
                translated_text: segment.translated_text.clone(),
                source_language: segment.source_language.clone(),
                target_language: segment.target_language.clone(),
            })
            .collect(),
        source_language: result.source_language.clone(),
        target_language: result.target_language.clone(),
    }
}

/// Human-facing operation label (`OCR`, `Translate`, `OCR + Translate`).
pub fn operation_label(operation: RegionOperation) -> &'static str {
    match operation {
        RegionOperation::Ocr => "OCR",
        RegionOperation::Translate => "Translate",
        RegionOperation::OcrTranslate => "OCR + Translate",
    }
}

/// Hook used by [`RegionJobRequest::operation`].
pub fn hook_for_operation(_operation: RegionOperation) -> &'static str {
    HOOK_IMAGE_REGION_ACTION
}

/// Well-known hooks exported for adapter code that must not re-declare strings.
pub const VIEWER_PLUGIN_HOOKS: &[&str] = &[HOOK_IMAGE_ACTION, HOOK_IMAGE_REGION_ACTION];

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
    fn request_sanitization_clamps_into_unit_square() {
        let request = RegionJobRequest {
            operation: RegionOperation::Ocr,
            plugin_id: None,
            params: BTreeMap::new(),
            x: 0.8,
            y: 0.9,
            width: 0.9,
            height: 0.9,
            layout: "single".to_owned(),
            canvas_x: 0.0,
            canvas_y: 0.0,
            canvas_width: 0.0,
            canvas_height: 0.0,
            preview: false,
            target_region_id: None,
        };
        let clean = request.sanitized();
        assert!((clean.x - 0.8).abs() < 1e-6);
        assert!((clean.width - 0.2).abs() < 1e-6);
        assert!((clean.height - 0.1).abs() < 1e-6);
        assert!(!clean.is_degenerate());

        let mut empty = request.clone();
        empty.width = 0.0;
        assert!(empty.sanitized().is_degenerate());
    }

    #[test]
    fn tool_state_machine_captures_only_when_armed_or_dragging() {
        assert!(RegionToolState::Inactive.is_inactive());
        assert!(!RegionToolState::Inactive.is_capturing());
        assert!(
            RegionToolState::Armed {
                tool: RegionToolKind::Ocr
            }
            .is_capturing()
        );
        assert!(
            RegionToolState::Dragging {
                tool: RegionToolKind::Both,
                start_x: 0.0,
                start_y: 0.0,
                current_x: 1.0,
                current_y: 1.0,
            }
            .is_capturing()
        );
        assert!(
            !RegionToolState::Pending {
                tool: RegionToolKind::Ocr,
                job_id: "j".to_owned()
            }
            .is_capturing()
        );
    }

    #[test]
    fn tool_kinds_map_to_protocol_operations() {
        assert_eq!(RegionToolKind::Ocr.operation(), RegionOperation::Ocr);
        assert_eq!(
            RegionToolKind::Translate.operation(),
            RegionOperation::Translate
        );
        assert_eq!(
            RegionToolKind::Both.operation(),
            RegionOperation::OcrTranslate
        );
        assert_eq!(RegionToolKind::Both.label(), "OCR + Translate");
    }

    #[test]
    fn result_projection_keeps_block_and_translation_indices() {
        let result = fw_protocol::plugin::RegionJobResult {
            operation: RegionOperation::OcrTranslate,
            ocr_blocks: vec![fw_protocol::plugin::OcrBlock {
                rect: fw_protocol::plugin::SourceRect {
                    x: 0.1,
                    y: 0.2,
                    width: 0.3,
                    height: 0.4,
                },
                text: "hello".to_owned(),
                confidence: 0.5,
                language: Some("en".to_owned()),
            }],
            translations: vec![fw_protocol::plugin::TranslationSegment {
                block_index: 0,
                source_text: "hello".to_owned(),
                translated_text: "xin chào".to_owned(),
                source_language: "en".to_owned(),
                target_language: "vi".to_owned(),
            }],
            source_language: Some("en".to_owned()),
            target_language: Some("vi".to_owned()),
        };
        let projected = project_region_result("job", "region", &result);
        assert_eq!(projected.ocr_blocks[0].text, "hello");
        assert_eq!(projected.translations[0].block_index, 0);
        assert_eq!(projected.translations[0].translated_text, "xin chào");
        assert_eq!(projected.operation, RegionOperation::OcrTranslate);
    }

    #[test]
    fn catalog_availability_filters_by_operation() {
        let catalog = ViewerPluginCatalog {
            plugins: vec![ViewerPluginSummary {
                id: "org.test.ocr".to_owned(),
                name: "OCR".to_owned(),
                version: "0.1.0".to_owned(),
                available: true,
                missing_capabilities: Vec::new(),
                hooks: vec![HOOK_IMAGE_REGION_ACTION.to_owned()],
                operations: vec![RegionOperation::Ocr],
                params: Vec::new(),
                models: Vec::new(),
            }],
            rejected: Vec::new(),
            search_dirs: Vec::new(),
        };
        assert!(catalog.available_for(RegionOperation::Ocr).is_some());
        assert!(catalog.available_for(RegionOperation::Translate).is_none());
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
