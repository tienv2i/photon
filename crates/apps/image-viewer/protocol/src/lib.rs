//! Typed domain protocol (commands, queries, events, per-app config, and lightweight state DTOs)
//! for `photon-image-viewer` (`0.1-dev`).
//!
//! Zero runtime, image decoder, or GUI dependencies.

pub mod config;
pub mod edit;
pub mod plugin;

use std::collections::BTreeMap;
use std::path::Path;

use fw_protocol::{ProtocolCommand, ProtocolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use config::{
    AppearanceConfig, CacheConfig, ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode,
    DecodeConfig, FilmstripConfig, FilmstripDiagnostics, HudAnchor, HudVisibility, IoDiagnostics,
    IoModeSetting, IoPolicyConfig, LegacyToolbarAlign, ManhwaFitMode, ReaderConfig,
    StartupOpenMode, StartupWindowFitMode, ToolbarConfig, ToolbarIconSize, ToolbarPlacement,
    VIEWER_CONFIG_VERSION, ViewerCompanionAppsConfig, ViewerConfig, ViewerQuickActionConfig,
    ViewerQuickActionId, ViewerQuickSlot, ViewerUiState, ViewerViewMode, ViewportBackground,
    ViewportDiagnostics, WindowConfig, WindowInstanceMode,
};
pub use edit::{
    ViewerAlphaMatte, ViewerColorAdjust, ViewerEditOp, ViewerEditRequest, ViewerEditState,
    ViewerExportFormat, ViewerExportJournalEntry, ViewerExportOptions, ViewerExportRequest,
    ViewerExportResult, ViewerPdfFit, ViewerPdfLayout, ViewerPdfPaper, ViewerPngCompression,
    ViewerPngFilter, ViewerPrintDestination, ViewerPrintRequest, ViewerResample,
    ViewerTiffCompression, view_transform_ops,
};
pub use plugin::{
    MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_EDGE, MIN_REGION_EDGE_PT, PREVIEW_DEBOUNCE_MS,
    PREVIEW_MOVE_EPSILON_PT, PluginActionJournalEntry, PluginActionMaterials, PluginJobStatus,
    PluginRegionEntry, RegionToolState, VIEWER_HOST_CAPABILITIES, VIEWER_PLUGIN_HOOKS,
    ViewerPluginActionRequest, ViewerPluginCatalog, ViewerPluginPanelState, ViewerPluginSummary,
    ViewerRegionSelection, ViewerRejectedPlugin, plugin_contrib_id,
};

pub const VIEWER_APP_SLUG: &str = "photon-image-viewer";
pub const VIEWER_APP_ID_BASE: &str = "io.github.tienv2i.Photon.ImageViewer";
pub const VIEWER_DISPLAY_NAME: &str = "Photon Viewer";
pub const VIEWER_ENV_PREFIX: &str = "PHOTON_VIEWER";

fn default_orientation_1() -> u8 {
    1
}
fn default_true() -> bool {
    true
}
fn default_manga_gap() -> u16 {
    8
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoadStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImageSummary {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub file_bytes: u64,
    #[serde(default = "default_orientation_1")]
    pub orientation: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ViewerState {
    pub revision: u64,
    pub content_generation: u64,
    #[serde(default)]
    pub collection_epoch: u64,
    pub playlist: Vec<String>,
    #[serde(default)]
    pub item_ids: Vec<u64>,
    pub current_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_item_id: Option<u64>,
    pub current_path: Option<String>,
    pub load_status: LoadStatus,
    #[serde(default)]
    pub scan_in_progress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_info: Option<ImageSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<ProtocolError>,
    pub fit_to_window: bool,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    #[serde(default)]
    pub rotation_deg: i16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
    #[serde(default)]
    pub view_mode: ViewerViewMode,
    #[serde(default = "default_true")]
    pub manga_rtl: bool,
    #[serde(default = "default_true")]
    pub manga_cover_separate: bool,
    #[serde(default = "default_manga_gap")]
    pub manga_page_gap_pt: u16,
    #[serde(default)]
    pub manhwa_fit_mode: ManhwaFitMode,
    /// Active plugin canvas region tool state machine (`Inactive` keeps legacy pan/zoom untouched).
    #[serde(default)]
    pub region_tool: RegionToolState,
    /// Currently active region-selecting plugin panel unique ID (`"plugin:<id>:<panel>"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_region_panel_id: Option<String>,
    /// Per-panel plugin runtime state (job progress, notice, kv/text outputs, region entries).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_panels: BTreeMap<String, ViewerPluginPanelState>,
    /// Latest plugin job status across Viewer (for CLI/MCP status polling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_plugin_job: Option<PluginJobStatus>,
    /// Whole-image plugin inspector sections (cleared on image change).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugin_inspector_sections: Vec<fw_protocol::plugin::PluginInspectorSection>,
    /// Discovered plugin catalog; `None` until the first `PluginList` (keeps boot lazy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_catalog: Option<ViewerPluginCatalog>,
    /// Quick Edit stack (`rotate`/`flip`/`crop`/`resize`) with undo/redo tails.
    #[serde(default)]
    pub edit: ViewerEditState,
    /// Discovered CUPS destinations; `None` until the first `PrintDestinations`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_destinations: Option<Vec<ViewerPrintDestination>>,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self {
            revision: 0,
            content_generation: 0,
            collection_epoch: 0,
            playlist: Vec::new(),
            item_ids: Vec::new(),
            current_index: None,
            active_item_id: None,
            current_path: None,
            load_status: LoadStatus::Idle,
            scan_in_progress: false,
            image_info: None,
            last_error: None,
            fit_to_window: true,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
            view_mode: ViewerViewMode::Single,
            manga_rtl: true,
            manga_cover_separate: true,
            manga_page_gap_pt: 8,
            manhwa_fit_mode: ManhwaFitMode::Auto,
            region_tool: RegionToolState::Inactive,
            active_region_panel_id: None,
            plugin_panels: BTreeMap::new(),
            active_plugin_job: None,
            plugin_inspector_sections: Vec::new(),
            plugin_catalog: None,
            edit: ViewerEditState::default(),
            print_destinations: None,
        }
    }
}

/// Canonical, transport/environment-independent projection of `ViewerState` used to
/// verify identical domain outcomes across GUI, Headless, and Sandbox Replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NormalizedViewerState {
    pub playlist_names: Vec<String>,
    pub current_index: Option<usize>,
    pub current_name: Option<String>,
    pub load_status: LoadStatus,
    pub image_info: Option<ImageSummary>,
    pub last_error_code: Option<String>,
    pub fit_to_window: bool,
    pub zoom_milli: i64,
    pub pan_x_milli: i64,
    pub pan_y_milli: i64,
    #[serde(default)]
    pub rotation_deg: i16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
    #[serde(default)]
    pub view_mode: ViewerViewMode,
    #[serde(default = "default_true")]
    pub manga_rtl: bool,
    #[serde(default = "default_true")]
    pub manga_cover_separate: bool,
    #[serde(default = "default_manga_gap")]
    pub manga_page_gap_pt: u16,
    #[serde(default)]
    pub manhwa_fit_mode: ManhwaFitMode,
}

impl ViewerState {
    pub fn normalized(&self) -> NormalizedViewerState {
        let base_name = |p: &str| -> String {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(p)
                .to_owned()
        };
        NormalizedViewerState {
            playlist_names: self.playlist.iter().map(|p| base_name(p)).collect(),
            current_index: self.current_index,
            current_name: self.current_path.as_deref().map(base_name),
            load_status: self.load_status,
            image_info: self.image_info.clone(),
            last_error_code: self.last_error.as_ref().map(|e| e.code.clone()),
            fit_to_window: self.fit_to_window,
            zoom_milli: (f64::from(self.zoom) * 1000.0).round() as i64,
            pan_x_milli: (f64::from(self.pan_x) * 1000.0).round() as i64,
            pan_y_milli: (f64::from(self.pan_y) * 1000.0).round() as i64,
            rotation_deg: self.rotation_deg.rem_euclid(360),
            flip_h: self.flip_h,
            flip_v: self.flip_v,
            view_mode: self.view_mode,
            manga_rtl: self.manga_rtl,
            manga_cover_separate: self.manga_cover_separate,
            manga_page_gap_pt: self.manga_page_gap_pt,
            manhwa_fit_mode: self.manhwa_fit_mode,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ViewerCommand {
    OpenFiles {
        paths: Vec<String>,
    },
    Open {
        path: String,
    },
    SelectIndex {
        index: usize,
    },
    Next,
    Previous,
    SetZoom {
        zoom: f32,
    },
    ZoomBy {
        factor: f32,
    },
    PanBy {
        dx: f32,
        dy: f32,
    },
    SetActualSize,
    ResetView,
    RotateLeft,
    RotateRight,
    ResetRotation,
    FlipHorizontal,
    FlipVertical,
    RemoveCurrentItem,
    SyncActiveIndex {
        index: usize,
    },
    SetViewMode {
        mode: ViewerViewMode,
    },
    SetReaderOptions {
        #[serde(default)]
        manga_rtl: Option<bool>,
        #[serde(default)]
        manga_cover_separate: Option<bool>,
        #[serde(default)]
        manga_page_gap_pt: Option<u16>,
        #[serde(default)]
        manhwa_fit_mode: Option<ManhwaFitMode>,
    },
    SetIoMode {
        mode: IoModeSetting,
    },
    /// Lazy plugin discovery (`refresh` re-reads manifests; never runs at boot).
    PluginList {
        #[serde(default)]
        refresh: bool,
    },
    /// Pre-warm a plugin worker and its active AI model in the background.
    PluginWarmup {
        plugin_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        panel_id: Option<String>,
    },
    /// Arm or switch a declarative plugin panel's canvas region tool (`pointer_mode: true` disarms capture).
    SetPluginPanelTool {
        panel_unique_id: String,
        #[serde(default)]
        pointer_mode: bool,
    },
    /// Invoke any Viewer plugin action (whole-image, panel action, or canvas region action).
    InvokePluginAction {
        request: ViewerPluginActionRequest,
    },
    /// Cancel an active plugin job (`job_id` / `plugin_id` omitted cancels whatever is active).
    CancelPluginJob {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plugin_id: Option<String>,
    },
    /// Persist updated parameters for a plugin (`plugins_state.json`), optionally cancelling active jobs.
    SetPluginParams {
        plugin_id: String,
        #[serde(default)]
        params: BTreeMap<String, serde_json::Value>,
        #[serde(default)]
        cancel_active: bool,
    },
    /// Clear all outputs and region overlays for one plugin panel.
    ClearPluginPanelResults {
        panel_unique_id: String,
    },
    /// Select an existing region entry inside a plugin panel.
    SelectPluginRegion {
        panel_unique_id: String,
        region_id: String,
    },
    /// Toggle an individual region overlay's canvas visibility (eye icon).
    TogglePluginRegionVisibility {
        panel_unique_id: String,
        region_id: String,
    },
    /// Remove a single region entry from a plugin panel.
    RemovePluginRegion {
        panel_unique_id: String,
        region_id: String,
    },
    /// Append one non-destructive Quick Edit step (`Rotate`/`Flip`/`Crop`/`Resize`).
    ApplyEditStep {
        op: ViewerEditOp,
    },
    /// Commit the staged edit request as the new Quick Edit stack.
    ApplyEdits {
        request: ViewerEditRequest,
    },
    /// Undo the last committed Quick Edit step.
    UndoEdit,
    /// Redo the last undone Quick Edit step.
    RedoEdit,
    /// Clear the Quick Edit stack and the redo tail.
    ResetEdits,
    /// Backup the original file (`.bak` if absent), overwrite atomically with the edit stack, and reload.
    SaveEditedInPlace,
    /// Backup the original file (`.bak` if absent), bake the Color & Light adjustment + edit stack
    /// atomically to disk, and reload.
    ApplyColorInPlace {
        color: ViewerColorAdjust,
    },
    /// Write the current image (edits + view transform baked) to `path`.
    ExportImage {
        request: ViewerExportRequest,
    },
    /// Render the image to PDF and submit it to a CUPS queue via `lp`.
    PrintImage {
        request: ViewerPrintRequest,
    },
    /// Discover CUPS destinations (`lpstat -a` / `lpstat -d`); never runs at boot.
    PrintDestinations {
        #[serde(default)]
        refresh: bool,
    },
    FocusWindow,
    ActivateWindow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activation_token: Option<String>,
    },
}

impl ProtocolCommand for ViewerCommand {
    fn command_name(&self) -> &str {
        match self {
            Self::OpenFiles { .. } => "open_files",
            Self::Open { .. } => "open",
            Self::SelectIndex { .. } => "select_index",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::SetZoom { .. } => "set_zoom",
            Self::ZoomBy { .. } => "zoom_by",
            Self::PanBy { .. } => "pan_by",
            Self::SetActualSize => "set_actual_size",
            Self::ResetView => "reset_view",
            Self::RotateLeft => "rotate_left",
            Self::RotateRight => "rotate_right",
            Self::ResetRotation => "reset_rotation",
            Self::FlipHorizontal => "flip_horizontal",
            Self::FlipVertical => "flip_vertical",
            Self::RemoveCurrentItem => "remove_current_item",
            Self::SyncActiveIndex { .. } => "sync_active_index",
            Self::SetViewMode { .. } => "set_view_mode",
            Self::SetReaderOptions { .. } => "set_reader_options",
            Self::SetIoMode { .. } => "set_io_mode",
            Self::PluginList { .. } => "plugin_list",
            Self::PluginWarmup { .. } => "plugin_warmup",
            Self::SetPluginPanelTool { .. } => "set_plugin_panel_tool",
            Self::InvokePluginAction { .. } => "invoke_plugin_action",
            Self::CancelPluginJob { .. } => "cancel_plugin_job",
            Self::SetPluginParams { .. } => "set_plugin_params",
            Self::ClearPluginPanelResults { .. } => "clear_plugin_panel_results",
            Self::SelectPluginRegion { .. } => "select_plugin_region",
            Self::TogglePluginRegionVisibility { .. } => "toggle_plugin_region_visibility",
            Self::RemovePluginRegion { .. } => "remove_plugin_region",
            Self::ApplyEditStep { .. } => "apply_edit_step",
            Self::ApplyEdits { .. } => "apply_edits",
            Self::UndoEdit => "undo_edit",
            Self::RedoEdit => "redo_edit",
            Self::ResetEdits => "reset_edits",
            Self::SaveEditedInPlace => "save_edited_in_place",
            Self::ApplyColorInPlace { .. } => "apply_color_in_place",
            Self::ExportImage { .. } => "export_image",
            Self::PrintImage { .. } => "print_image",
            Self::PrintDestinations { .. } => "print_destinations",
            Self::FocusWindow => "focus_window",
            Self::ActivateWindow { .. } => "activate_window",
        }
    }

    fn journal_paths(&self) -> Vec<&str> {
        match self {
            Self::OpenFiles { paths } => paths.iter().map(String::as_str).collect(),
            Self::Open { path } => vec![path.as_str()],
            _ => Vec::new(),
        }
    }

    /// Plugin discovery and region jobs touch disk and out-of-process code, so sandbox replay
    /// skips them instead of pretending a missing plugin produced the recorded outcome. Pure
    /// region state edits (`set_region_tool`, `set_region_options`, `clear_region_result`)
    /// stay replayable so a journal still reproduces the sidebar/overlay state.
    /// Export/print write files and hand work to external printers, so they are excluded the
    /// same way plugin discovery and region jobs are. Pure stack edits stay replayable.
    fn is_replayable(&self) -> bool {
        !matches!(
            self,
            Self::PluginList { .. }
                | Self::PluginWarmup { .. }
                | Self::InvokePluginAction { .. }
                | Self::CancelPluginJob { .. }
                | Self::SetPluginParams { .. }
                | Self::ExportImage { .. }
                | Self::PrintImage { .. }
                | Self::PrintDestinations { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ViewerQuery {
    State,
    NormalizedState,
    Schema,
    IoDiagnostics,
    FilmstripStatus,
    ViewportDiagnostics,
    Config,
    SupportedFormats,
    /// Discovered plugin catalog (`None` until the first `PluginList`, keeps boot lazy).
    Plugins,
    /// Quick Edit stack + last export result.
    Edits,
    /// Discovered CUPS destinations (`None` until the first `PrintDestinations`).
    PrintDestinations,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ViewerEvent {
    StateChanged {
        revision: u64,
        current_index: Option<usize>,
    },
    ContentReady {
        revision: u64,
        content_generation: u64,
        path: String,
        width: u32,
        height: u32,
    },
    ContentFailed {
        revision: u64,
        content_generation: u64,
        path: String,
        error: ProtocolError,
    },
    DirectoryScanUpdated {
        revision: u64,
        collection_epoch: u64,
        total_items: usize,
        scan_in_progress: bool,
    },
    PluginJobUpdated {
        revision: u64,
        job_id: String,
        plugin_id: String,
        status: PluginJobStatus,
    },
}

pub fn protocol_schemas() -> serde_json::Value {
    serde_json::json!({
        "command": schemars::schema_for!(ViewerCommand),
        "query": schemars::schema_for!(ViewerQuery),
        "event": schemars::schema_for!(ViewerEvent),
        "state": schemars::schema_for!(ViewerState),
        "config": schemars::schema_for!(ViewerConfig),
        "io_diagnostics": schemars::schema_for!(IoDiagnostics),
        "filmstrip_diagnostics": schemars::schema_for!(FilmstripDiagnostics),
        "viewport_diagnostics": schemars::schema_for!(ViewportDiagnostics),
        "plugin_catalog": schemars::schema_for!(ViewerPluginCatalog),
        "plugin_action_request": schemars::schema_for!(ViewerPluginActionRequest),
        "plugin_panel_state": schemars::schema_for!(ViewerPluginPanelState),
        "edit_op": schemars::schema_for!(ViewerEditOp),
        "edit_request": schemars::schema_for!(ViewerEditRequest),
        "edit_state": schemars::schema_for!(ViewerEditState),
        "export_request": schemars::schema_for!(ViewerExportRequest),
        "export_result": schemars::schema_for!(ViewerExportResult),
        "print_request": schemars::schema_for!(ViewerPrintRequest),
        "print_destination": schemars::schema_for!(ViewerPrintDestination),
        "pdf_layout": schemars::schema_for!(ViewerPdfLayout),
    })
}

/// Partition an ordered playlist into Manga/Book spreads:
/// - When `separate_cover` is `true` and `count > 1`, page `0` stands alone as `[0]`.
/// - Landscape pages (`w > h`) stand alone as 1-page spreads.
/// - Adjacent non-landscape pages pair as `[i, i + 1]`.
pub fn compute_dual_spreads(
    count: usize,
    sizes: &[Option<[u32; 2]>],
    separate_cover: bool,
) -> Vec<Vec<usize>> {
    if count == 0 {
        return Vec::new();
    }
    let is_landscape = |idx: usize| -> bool {
        sizes
            .get(idx)
            .and_then(|s| *s)
            .is_some_and(|[w, h]| w > 0 && h > 0 && w > h)
    };
    let mut spreads = Vec::new();
    let mut i = 0;
    if separate_cover && count > 1 {
        spreads.push(vec![0]);
        i = 1;
    }
    while i < count {
        if is_landscape(i) || i + 1 >= count || is_landscape(i + 1) {
            spreads.push(vec![i]);
            i += 1;
        } else {
            spreads.push(vec![i, i + 1]);
            i += 2;
        }
    }
    spreads
}

/// Resolve `(left_page_index, right_page_index)` for the spread containing `current_index`.
pub fn dual_spread_slots(
    count: usize,
    sizes: &[Option<[u32; 2]>],
    current_index: Option<usize>,
    separate_cover: bool,
    manga_rtl: bool,
) -> (Option<usize>, Option<usize>) {
    let spreads = compute_dual_spreads(count, sizes, separate_cover);
    if spreads.is_empty() {
        return (None, None);
    }
    let cur = current_index.unwrap_or(0).min(count - 1);
    let spread = spreads
        .iter()
        .find(|sp| sp.contains(&cur))
        .unwrap_or(&spreads[0]);
    if spread.len() == 1 {
        (Some(spread[0]), None)
    } else if manga_rtl {
        (Some(spread[1]), Some(spread[0]))
    } else {
        (Some(spread[0]), Some(spread[1]))
    }
}

/// Step forward (`delta > 0`) or backward (`delta < 0`) by whole Manga spreads.
pub fn step_dual_spread_index(
    count: usize,
    sizes: &[Option<[u32; 2]>],
    current_index: Option<usize>,
    separate_cover: bool,
    delta: isize,
) -> Option<usize> {
    let spreads = compute_dual_spreads(count, sizes, separate_cover);
    if spreads.is_empty() {
        return None;
    }
    let cur = current_index.unwrap_or(0).min(count - 1);
    let cur_sp = spreads.iter().position(|sp| sp.contains(&cur)).unwrap_or(0) as isize;
    let next_sp = (cur_sp + delta).rem_euclid(spreads.len() as isize) as usize;
    spreads.get(next_sp).and_then(|sp| sp.first().copied())
}

#[cfg(test)]
mod reader_tests {
    use super::*;

    #[test]
    fn dual_spread_partition_and_step_work() {
        let sizes = vec![
            Some([800, 1200]),
            Some([800, 1200]),
            Some([800, 1200]),
            Some([1600, 900]),
            Some([800, 1200]),
        ];
        assert_eq!(
            compute_dual_spreads(sizes.len(), &sizes, true),
            vec![vec![0], vec![1, 2], vec![3], vec![4]]
        );
        assert_eq!(
            dual_spread_slots(sizes.len(), &sizes, Some(1), true, true),
            (Some(2), Some(1))
        );
        assert_eq!(
            step_dual_spread_index(sizes.len(), &sizes, Some(1), true, 1),
            Some(3)
        );
        assert_eq!(
            step_dual_spread_index(sizes.len(), &sizes, Some(3), true, -1),
            Some(1)
        );
    }
}
