//! Pure-Rust serde DTOs for readiness, capabilities, screenshots, and semantic UI trees.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_timeout_ms() -> u64 {
    3_000
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CapabilitySet {
    pub headless: bool,
    pub ipc_control: bool,
    pub mcp_stdio: bool,
    pub journal: bool,
    pub replay: bool,
    pub automation: bool,
    pub screenshot: bool,
    pub ui_tree: bool,
    pub gui_input: bool,
}

impl CapabilitySet {
    pub fn headless_default() -> Self {
        Self {
            headless: true,
            ipc_control: true,
            mcp_stdio: true,
            journal: true,
            replay: true,
            automation: true,
            screenshot: false,
            ui_tree: false,
            gui_input: false,
        }
    }

    pub fn gui_default() -> Self {
        Self {
            headless: false,
            ipc_control: true,
            mcp_stdio: true,
            journal: true,
            replay: true,
            automation: true,
            screenshot: true,
            ui_tree: true,
            gui_input: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReadinessMilestones {
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_ready_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_ready_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_ready_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gui_frame_ready_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InstanceStatusReport {
    pub app_id: String,
    pub display_name: String,
    pub profile: String,
    pub instance_id: String,
    pub mode: String,
    pub pid: u32,
    pub version: String,
    pub protocol_version: u32,
    pub boot_id: String,
    pub revision: u64,
    pub content_generation: u64,
    pub shutting_down: bool,
    pub readiness: ReadinessMilestones,
    pub capabilities: CapabilitySet,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RectBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SemanticNode {
    pub id: String,
    pub role: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<RectBounds>,
    pub enabled: bool,
    pub selected: bool,
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiTreeReport {
    pub window_id: String,
    pub captured_at_ms: u64,
    pub frame_id: u64,
    pub rendered_revision: u64,
    pub rendered_generation: u64,
    pub window_size: [u32; 2],
    pub pixels_per_point: f32,
    pub scope_note: String,
    pub nodes: Vec<SemanticNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenshotRequest {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_generation: Option<u64>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenshotArtifact {
    pub request_id: String,
    pub window_id: String,
    pub captured_at_ms: u64,
    pub width: u32,
    pub height: u32,
    pub encoding: String,
    pub artifact_path: String,
    pub byte_len: u64,
    pub frame_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_generation: Option<u64>,
    pub capture_latency_ms: f64,
    pub scope_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuiActionRequest {
    pub request_id: String,
    pub target_id: String,
    pub action: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticsReport {
    pub status: InstanceStatusReport,
    pub recent_errors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_path: Option<String>,
    pub log_dir: String,
    pub screenshot_dir: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResizeUnit {
    #[default]
    Px,
    Pt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowResizeRequest {
    pub request_id: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub unit: ResizeUnit,
    #[serde(default = "default_true")]
    pub unmaximize: bool,
    #[serde(default)]
    pub allow_below_min: bool,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WindowControlAction {
    WakeUp,
    Restore,
    Unmaximize,
    Maximize,
    Minimize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowControlRequest {
    pub request_id: String,
    pub action: WindowControlAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_token: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WindowGeometryReport {
    pub request_id: String,
    pub window_id: String,
    pub width_px: u32,
    pub height_px: u32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub pixels_per_point: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimized: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximized: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fullscreen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DebugRequest {
    Screenshot(ScreenshotRequest),
    UiTree {
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
    },
    GuiAction(GuiActionRequest),
    ResizeWindow(WindowResizeRequest),
    WindowControl(WindowControlRequest),
    Inspect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DebugResponse {
    Screenshot(ScreenshotArtifact),
    UiTree(UiTreeReport),
    GuiActionAck {
        request_id: String,
        target_id: String,
        handled: bool,
    },
    WindowGeometry(WindowGeometryReport),
    Inspect(DiagnosticsReport),
}
