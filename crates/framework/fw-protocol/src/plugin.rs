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
];

// ---------------------------------------------------------------------------
// Hooks & operations
// ---------------------------------------------------------------------------

/// Hook invoked for a whole-image action (Phase 1 plugin engine).
pub const HOOK_IMAGE_ACTION: &str = "viewer.image_action";
/// Hook invoked for a selected image region (Phase 2 OCR/Translate).
pub const HOOK_IMAGE_REGION_ACTION: &str = "viewer.image_region_action.v1";

/// Plugin hook identifier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginHook {
    #[default]
    ImageAction,
    ImageRegionAction,
}

impl PluginHook {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ImageAction => HOOK_IMAGE_ACTION,
            Self::ImageRegionAction => HOOK_IMAGE_REGION_ACTION,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginRuntime {
    #[serde(default = "default_true")]
    pub lazy_init: bool,
    #[serde(default = "default_true")]
    pub keep_warm: bool,
    #[serde(default = "default_idle_shutdown_ms")]
    pub idle_shutdown_ms: u64,
}

impl Default for PluginRuntime {
    fn default() -> Self {
        Self {
            lazy_init: true,
            keep_warm: true,
            idle_shutdown_ms: default_idle_shutdown_ms(),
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

/// One declarative plugin parameter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginParamSpec {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: PluginParamKind,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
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
}

/// Persisted per-plugin user state (enabled/disabled toggle + configured parameters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginUserEntryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
}

impl Default for PluginUserEntryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            params: BTreeMap::new(),
        }
    }
}

/// Shared user plugin enablement & parameter store (`plugins_state.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginsUserConfig {
    pub plugins: BTreeMap<String, PluginUserEntryConfig>,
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RegionJobResult {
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
    Cancel {
        #[serde(default = "default_schema_version")]
        schema_version: u32,
        job_id: String,
    },
}

impl PluginRequest {
    pub fn job_id(&self) -> &str {
        match self {
            Self::Run { job_id, .. } | Self::Cancel { job_id, .. } => job_id,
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
}
