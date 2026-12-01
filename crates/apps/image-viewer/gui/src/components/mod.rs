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
pub mod quick_edit_panel;
pub mod quick_edit_preview;
pub mod region_mapper;
pub mod region_overlay;
pub mod region_panel;
pub mod region_tool;
pub mod settings_dialog;
pub mod status_bar;
pub mod top_bar;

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
    /// Arm/disarm confirmed by the sidebar (`true` = disarmed / pointer mode).
    RegionToolToggled(bool),
    /// Explicitly switch OCR canvas mode (`false` = draw Region marquee, `true` = Pointer pan/select).
    SetOcrPointerMode(bool),
    /// Apply OCR/Translate options immediately on dropdown/popover selection.
    ApplyRegionOptions(viewer_protocol::RegionOcrConfig),
    /// Show/hide overlay layers without resubmitting the job.
    ToggleRegionOverlay {
        ocr: Option<bool>,
        translation: Option<bool>,
    },
    /// Open Settings directly on Tab `Plugins` (and optional plugin detail modal).
    OpenOcrPluginSettings(Option<String>),
    /// Re-run a specific region entry (or last region if `None`).
    RetryRegionEntry(Option<String>),
    /// Copy arbitrary text (from Original / Translated box) to the clipboard.
    CopyText(String),
    /// Show/hide the OCR & Translate sidebar card stack.
    ToggleRegionPanel,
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
    /// User clicked Region tool when no OCR plugin is installed/enabled.
    RegionNoPluginInstalled,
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
