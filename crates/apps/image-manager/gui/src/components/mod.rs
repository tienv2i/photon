//! App-local UI components specific to `photon-image-manager`.

pub mod batch_dialogs;
pub mod nav_and_filter_bar;
pub mod plugin_action_dialog;
pub mod settings_dialog;
pub mod sidebars;
pub mod status_bar;
pub mod top_bar;
pub mod views;

use egui::Pos2;
use manager_protocol::{BatchActionKind, ManagerCommand};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagerMenuKind {
    File,
    Edit,
    View,
    Actions,
    Window,
    Help,
    Sort,
    HeaderOverflow,
    Workspace,
}

#[derive(Debug, Clone)]
pub enum ManagerUiIntent {
    OpenFolderDialogRequested,
    TogglePathEdit(bool),
    FolderInputChanged(String),
    SubmitFolderInput,
    ToggleFilterBar,
    ToggleThumbnails,
    FilterQueryChanged(String),
    ClearOrCloseFilter,
    CopyFilesRequested(Vec<String>),
    PasteFilesRequested,
    CopyImageContentRequested(String),
    CopyPathRequested(String),
    RevealInFolderRequested(String),
    StartRenameRequested(String),
    StartNewFolderRequested,
    CopyToRequested(Vec<String>),
    MoveToRequested(Vec<String>),
    DuplicateRequested(Vec<String>),
    TrashRequested(Vec<String>),
    DeletePermanentlyPrompt(Vec<String>),
    OpenBatchDialog(BatchActionKind, Vec<String>),
    PluginActionsMenuClicked(String),
    OpenInViewerRequested(String),
    EditInEditorRequested(String),
    OpenExternallyRequested(String),
    OpenWithRequested(String),
    ToggleFolderExpand(String),
    EntryClicked {
        path: String,
        ctrl: bool,
        shift: bool,
    },
    EntryDoubleClicked {
        path: String,
        is_dir: bool,
        is_image: bool,
    },
    OpenEntryContextMenu {
        path: String,
        pos: Pos2,
    },
    OpenQuickAccessContextMenu {
        path: String,
        pos: Pos2,
    },
    ToggleExplorerRoot,
    ToggleQuickAccessPanel,
    ToggleExplorerPanel,
    TogglePreviewPanel,
    ToggleInfoPanel,
    ResetLayoutRequested,
    ToggleFullscreen,
    SetThemeMode(comp_egui_kit::ThemeMode),
    OpenSettings,
    OpenShortcuts,
    SelectAllRequested,
    LocateSelectedRequested,
    QuitRequested,
    Domain(ManagerCommand),
}
