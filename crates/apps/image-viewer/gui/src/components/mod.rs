//! App-local UI components specific to `photon-image-viewer`.
//!
//! Kept inside `viewer-gui` (L3) rather than promoted to `crates/components/*` (L2)
//! because these components bind directly to Viewer domain concepts (`ViewerCommand`,
//! `ViewerState`, playlist navigation, filmstrip thumbnails, and Viewer preferences).

pub mod canvas_stage;
pub mod color_panel;
pub mod export_dialog;
pub mod filmstrip;
pub mod inspector_panel;
pub mod plugin_panel;
pub mod quick_edit_panel;
pub mod quick_edit_preview;
pub mod region_mapper;
pub mod region_overlay;
pub mod region_tool;
pub mod settings_dialog;
pub mod status_bar;
pub mod top_bar;

use std::collections::BTreeMap;

use egui::{Pos2, Rect};
use viewer_protocol::ViewerCommand;

#[derive(Debug, Clone, PartialEq)]
pub enum ViewerUiIntent {
    OpenDialogRequested,
    OpenFolderDialogRequested,
    RefreshRequested,
    OpenWithDialogRequested,
    CopyImageContentRequested,
    CopyPathRequested,
    CopyToRequested,
    MoveToRequested,
    MoveToTrashRequested,
    DeletePermanentRequested,
    ContextMenuRequested {
        pos: Pos2,
        target_path: Option<String>,
        target_item_id: Option<u64>,
    },
    ReaderOptionsClicked {
        anchor: Pos2,
        button_rect: Rect,
    },
    WorkspaceMenuClicked {
        anchor: Pos2,
        button_rect: Rect,
    },
    ManhwaVisibleIndexChanged(usize),
    /// Show/hide any declarative plugin sidebar panel (`unique_id = "plugin:<id>:<panel>"`).
    TogglePluginPanel(String),
    /// Open or toggle a declarative plugin panel's options popover.
    TogglePluginPanelOptions {
        unique_id: String,
        anchor: Pos2,
        button_rect: Rect,
    },
    /// Switch a declarative plugin panel's tool mode (`false` = draw Region marquee, `true` = Pointer pan/select).
    SetPluginPanelToolMode {
        unique_id: String,
        pointer_mode: bool,
    },
    /// Persist updated manifest parameter values for a plugin (and optionally cancel invalidating active jobs).
    UpdatePluginParams {
        plugin_id: String,
        params: BTreeMap<String, serde_json::Value>,
        cancel_active: bool,
    },
    /// Execute any plugin action triggered from quick actions, context menus, options menus, or panels.
    InvokePluginQuickAction {
        plugin_id: String,
        action_id: String,
        hook: Option<String>,
        panel_id: Option<String>,
    },
    /// Open Settings directly on Tab `Plugins` (and optional plugin detail modal).
    OpenPluginSettings(Option<String>),
    /// Re-run a specific region entry on a plugin panel (or the panel's active region).
    RetryPluginRegion {
        panel_unique_id: String,
        region_id: Option<String>,
    },
    /// Open a path returned in a plugin action's `open_paths`.
    OpenPluginOutputPath(String),
    /// Copy arbitrary text to the clipboard.
    CopyText(String),
    /// Show/hide the Quick Edit (rotate / flip / crop / resize) sidebar card.
    ToggleQuickEditPanel,
    /// Open the Export / Print modal on the Export tab.
    OpenExportDialog,
    /// Open the Export / Print modal on the Print tab.
    OpenPrintDialog,
    /// Marquee drag was below the minimum edge (`24pt`); nothing was submitted.
    RegionSelectionTooSmall,
    /// The current layout (Dual / Vertical) has no region mapper yet.
    RegionSelectionUnsupported,
    ManhwaScrollToIndex(usize),
    Domain(ViewerCommand),
    ToggleFullscreen,
    ToggleFilmstrip,
    ToggleFilmstripOverlay,
    ToggleColorPanel,
    ToggleAppearance,
    ToggleInfo,
    ToggleInspector,
    SetThemeMode(comp_egui_kit::ThemeMode),
    ResetLayoutRequested,
    EditImageRequested,
    BackToManagerRequested,
    QuitRequested,
}
