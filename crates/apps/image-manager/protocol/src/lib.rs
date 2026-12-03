//! Typed domain protocol (commands, queries, events, per-app config, and state DTOs)
//! for `photon-image-manager`.
//!
//! Zero runtime, image decoder, or GUI dependencies.

pub mod batch;
pub mod config;

use std::path::Path;

use fw_protocol::{ProtocolCommand, ProtocolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use batch::{
    BatchActionKind, BatchCropAnchor, BatchCropCoordMode, BatchCropUnit, BatchFlipAxis,
    BatchItemOutcome, BatchItemStatus, BatchJobStatus, BatchJobSummary, BatchOutputMode,
    BatchOutputOptions, BatchResample, BatchResizeMode, BatchRotateAngle,
};

pub use config::{
    AppearanceConfig, ConfigAntiAliasingMode, ConfigFontChoice, ConfigThemeMode, IoModeSetting,
    MANAGER_CONFIG_VERSION, ManagerBehaviorConfig, ManagerCacheConfig, ManagerCompanionAppsConfig,
    ManagerConfig, ManagerQuickActionConfig, ManagerQuickActionId, ManagerSortField,
    ManagerSortOrder, ManagerThumbSize, ManagerViewMode, StartupFolderMode, StartupWindowMode,
    ThumbDiagnostics,
};

pub const MANAGER_APP_SLUG: &str = "photon-image-manager";
pub const MANAGER_APP_ID_BASE: &str = "io.github.tienv2i.Photon.ImageManager";
pub const MANAGER_DISPLAY_NAME: &str = "Photon Manager";
pub const MANAGER_ENV_PREFIX: &str = "PHOTON_MANAGER";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Crumb {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ManagerEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_image: bool,
    pub size: u64,
    pub modified_ms: u64,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SelectionInfo {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub is_dir: bool,
    pub is_image: bool,
    pub size: u64,
    pub modified_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ManagerState {
    pub revision: u64,
    pub listing_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_folder: Option<String>,
    pub breadcrumbs: Vec<Crumb>,
    pub entries: Vec<ManagerEntry>,
    pub selection: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_info: Option<SelectionInfo>,
    pub favorites: Vec<String>,
    pub view_mode: ManagerViewMode,
    pub sort_field: ManagerSortField,
    pub sort_order: ManagerSortOrder,
    pub thumb_size: ManagerThumbSize,
    pub show_hidden: bool,
    pub scan_in_progress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<ProtocolError>,
    #[serde(default)]
    pub focus_request_seq: u64,
    #[serde(default)]
    pub reveal_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_batch: Option<BatchJobStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_batch_summary: Option<BatchJobSummary>,
}

impl Default for ManagerState {
    fn default() -> Self {
        Self {
            revision: 0,
            listing_epoch: 0,
            current_folder: None,
            root_folder: None,
            breadcrumbs: Vec::new(),
            entries: Vec::new(),
            selection: Vec::new(),
            selection_info: None,
            favorites: Vec::new(),
            view_mode: ManagerViewMode::Grid,
            sort_field: ManagerSortField::Name,
            sort_order: ManagerSortOrder::Asc,
            thumb_size: ManagerThumbSize::M,
            show_hidden: false,
            scan_in_progress: false,
            last_error: None,
            focus_request_seq: 0,
            reveal_seq: 0,
            active_batch: None,
            last_batch_summary: None,
        }
    }
}

impl ManagerState {
    pub fn normalized(&self) -> Self {
        let mut copy = self.clone();
        copy.revision = 0;
        copy.listing_epoch = 0;
        copy.focus_request_seq = 0;
        copy.reveal_seq = 0;
        copy.scan_in_progress = false;
        copy.active_batch = None;
        copy.last_batch_summary = None;
        copy.current_folder = copy.current_folder.as_deref().map(normalize_path_str);
        copy.root_folder = copy.root_folder.as_deref().map(normalize_path_str);
        for c in &mut copy.breadcrumbs {
            c.path = normalize_path_str(&c.path);
        }
        for e in &mut copy.entries {
            e.path = normalize_path_str(&e.path);
        }
        for s in &mut copy.selection {
            *s = normalize_path_str(s);
        }
        copy
    }
}

fn normalize_path_str(raw: &str) -> String {
    Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| format!("<path>/{s}"))
        .unwrap_or_else(|| "<path>".to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ManagerCommand {
    /// Open folder (updates root folder and current folder). Also handles file paths by opening
    /// their parent directory and selecting that file.
    OpenFolder {
        path: String,
    },
    /// Open the parent folder of `path` (preserving root when inside it), reveal and select the file.
    RevealFile {
        path: String,
    },
    /// Navigate within existing Explorer root tree (`breadcrumbs` / subfolder click) without resetting root_folder.
    Navigate {
        path: String,
    },
    NavigateUp,
    Refresh,
    Select {
        paths: Vec<String>,
    },
    SetViewMode {
        mode: ManagerViewMode,
    },
    SetSortField {
        field: ManagerSortField,
    },
    SetSortOrder {
        order: ManagerSortOrder,
    },
    SetThumbSize {
        size: ManagerThumbSize,
    },
    SetShowHidden {
        show: bool,
    },
    AddFavorite {
        path: String,
    },
    RemoveFavorite {
        path: String,
    },
    MoveFavorite {
        path: String,
        up: bool,
    },
    RenamePath {
        path: String,
        new_name: String,
    },
    CreateFolder {
        parent: String,
        name: String,
    },
    DuplicatePaths {
        paths: Vec<String>,
    },
    CopyTo {
        paths: Vec<String>,
        destination: String,
    },
    MoveTo {
        paths: Vec<String>,
        destination: String,
    },
    Trash {
        paths: Vec<String>,
    },
    DeletePermanently {
        paths: Vec<String>,
    },
    /// Separated batch rotate on eligible raster images in `paths`.
    BatchRotate {
        paths: Vec<String>,
        angle: BatchRotateAngle,
        #[serde(default)]
        output: BatchOutputOptions,
    },
    /// Separated batch flip on eligible raster images in `paths`.
    BatchFlip {
        paths: Vec<String>,
        axis: BatchFlipAxis,
        #[serde(default)]
        output: BatchOutputOptions,
    },
    /// Separated batch resize (Fit / Fill & Pad with color / Stretch) on eligible raster images.
    BatchResize {
        paths: Vec<String>,
        mode: BatchResizeMode,
        width: u32,
        height: u32,
        #[serde(default)]
        resample: BatchResample,
        #[serde(default = "default_pad_color_rgba")]
        pad_color_rgba: [u8; 4],
        #[serde(default)]
        output: BatchOutputOptions,
    },
    /// Separated batch crop (X/Y or 9-point Anchor) on eligible raster images.
    BatchCrop {
        paths: Vec<String>,
        coord_mode: BatchCropCoordMode,
        #[serde(default)]
        unit: BatchCropUnit,
        #[serde(default)]
        x: u32,
        #[serde(default)]
        y: u32,
        #[serde(default)]
        anchor: BatchCropAnchor,
        width: u32,
        height: u32,
        #[serde(default)]
        output: BatchOutputOptions,
    },
    /// Cancel any currently running background batch job.
    CancelBatchJob,
    SetIoMode {
        mode: IoModeSetting,
    },
    FocusWindow,
    ActivateWindow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activation_token: Option<String>,
    },
    DebugUiAction {
        target_id: String,
        action: String,
    },
}

impl ProtocolCommand for ManagerCommand {
    fn command_name(&self) -> &'static str {
        match self {
            Self::OpenFolder { .. } => "open_folder",
            Self::RevealFile { .. } => "reveal_file",
            Self::Navigate { .. } => "navigate",
            Self::NavigateUp => "navigate_up",
            Self::Refresh => "refresh",
            Self::Select { .. } => "select",
            Self::SetViewMode { .. } => "set_view_mode",
            Self::SetSortField { .. } => "set_sort_field",
            Self::SetSortOrder { .. } => "set_sort_order",
            Self::SetThumbSize { .. } => "set_thumb_size",
            Self::SetShowHidden { .. } => "set_show_hidden",
            Self::AddFavorite { .. } => "add_favorite",
            Self::RemoveFavorite { .. } => "remove_favorite",
            Self::MoveFavorite { .. } => "move_favorite",
            Self::RenamePath { .. } => "rename_path",
            Self::CreateFolder { .. } => "create_folder",
            Self::DuplicatePaths { .. } => "duplicate_paths",
            Self::CopyTo { .. } => "copy_to",
            Self::MoveTo { .. } => "move_to",
            Self::Trash { .. } => "trash",
            Self::DeletePermanently { .. } => "delete_permanently",
            Self::BatchRotate { .. } => "batch_rotate",
            Self::BatchFlip { .. } => "batch_flip",
            Self::BatchResize { .. } => "batch_resize",
            Self::BatchCrop { .. } => "batch_crop",
            Self::CancelBatchJob => "cancel_batch_job",
            Self::SetIoMode { .. } => "set_io_mode",
            Self::FocusWindow => "focus_window",
            Self::ActivateWindow { .. } => "activate_window",
            Self::DebugUiAction { .. } => "debug_ui_action",
        }
    }

    fn is_replayable(&self) -> bool {
        !matches!(
            self,
            Self::DebugUiAction { .. } | Self::FocusWindow | Self::ActivateWindow { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum ManagerQuery {
    State,
    NormalizedState,
    Schema,
    ListFolders { path: String },
    Config,
    ThumbDiagnostics,
    SupportedFormats,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ManagerEvent {
    StateChanged {
        revision: u64,
        listing_epoch: u64,
    },
    UiActionRequested {
        request_id: String,
        target_id: String,
        action: String,
    },
    ErrorRaised {
        revision: u64,
        error: ProtocolError,
    },
    BatchProgress {
        revision: u64,
        status: BatchJobStatus,
    },
    BatchCompleted {
        revision: u64,
        summary: BatchJobSummary,
    },
}

fn default_pad_color_rgba() -> [u8; 4] {
    [0, 0, 0, 255]
}

pub fn protocol_schemas() -> serde_json::Value {
    serde_json::json!({
        "app": MANAGER_APP_SLUG,
        "command": schemars::schema_for!(ManagerCommand),
        "query": schemars::schema_for!(ManagerQuery),
        "event": schemars::schema_for!(ManagerEvent),
        "state": schemars::schema_for!(ManagerState),
        "config": schemars::schema_for!(ManagerConfig),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_config_sanitizes_and_protocol_normalizes() {
        let cfg = ManagerConfig {
            appearance: AppearanceConfig {
                ui_scale_pct: 999,
                font_scale_pct: 10,
                ..Default::default()
            },
            manager: ManagerBehaviorConfig {
                startup_folder_mode: StartupFolderMode::CustomFolder,
                custom_startup_folder: Some("  /tmp/custom  ".to_owned()),
                remember_ui_state: false,
                ..Default::default()
            },
            ..Default::default()
        }
        .sanitized();
        assert_eq!(cfg.appearance.ui_scale_pct, 200);
        assert_eq!(cfg.appearance.font_scale_pct, 75);
        assert_eq!(
            cfg.manager.custom_startup_folder.as_deref(),
            Some("/tmp/custom")
        );
        assert!(!cfg.manager.remember_last_folder);
        assert!(!cfg.manager.remember_ui_state);

        let st = ManagerState {
            revision: 9,
            current_folder: Some("/tmp/album".to_owned()),
            ..Default::default()
        };
        let norm = st.normalized();
        assert_eq!(norm.revision, 0);
        assert_eq!(norm.current_folder.as_deref(), Some("<path>/album"));
    }
}
