//! App-local UI components specific to `photon-image-viewer`.
//!
//! Kept inside `viewer-gui` (L3) rather than promoted to `crates/components/*` (L2)
//! because these components bind directly to Viewer domain concepts (`ViewerCommand`,
//! `ViewerState`, playlist navigation, filmstrip thumbnails, and Viewer preferences).

pub mod canvas_stage;
pub mod color_panel;
pub mod filmstrip;
pub mod inspector_panel;
pub mod settings_dialog;
pub mod status_bar;
pub mod top_bar;

use egui::{Pos2, Rect};
use viewer_protocol::ViewerCommand;

#[derive(Debug, Clone)]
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
    ManhwaScrollToIndex(usize),
    Domain(ViewerCommand),
    ToggleFullscreen,
    ToggleFilmstrip,
    ToggleFilmstripOverlay,
    ToggleColorPanel,
    ToggleAppearance,
    ToggleInspector,
    SetThemeMode(comp_egui_kit::ThemeMode),
    ResetLayoutRequested,
    EditImageRequested,
    BackToManagerRequested,
    QuitRequested,
}
