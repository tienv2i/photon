//! App-local UI components for `photon-image-editor` built directly on `comp-egui-kit`.

pub mod canvas_stage;
pub mod doc_tabs;
pub mod right_panels;
pub mod settings_dialog;
pub mod status_bar;
pub mod tool_rail;
pub mod top_bar;

use comp_egui_viewport::SemanticCollector;
use editor_protocol::{DocumentId, EditorCommand, LayerId, SelectionMode};
use egui::Rect;

pub const TOOLBAR_BTN_SIZE: f32 = 24.0;

pub fn push_semantic(
    semantics: &mut SemanticCollector,
    id: impl Into<String>,
    role: impl Into<String>,
    label: impl Into<String>,
    rect: Rect,
    selected: bool,
) {
    semantics.push_node(id, role, label, Some(rect), true, selected, None);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorMenuKind {
    File,
    Edit,
    Image,
    Layer,
    Select,
    View,
    Window,
    Help,
    Appearance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPickerTarget {
    Foreground,
    Background,
    CanvasBackground,
    NewDocBackground,
    GridColor,
}

#[derive(Debug, Clone)]
pub struct PasteOptionsState {
    pub doc_id: DocumentId,
    pub layer_id: LayerId,
    pub layer_name: String,
    pub width: u32,
    pub height: u32,
    pub paste_cursor_offset: Option<[i32; 2]>,
    pub source_label: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct SelectionToolOptions {
    pub mode: SelectionMode,
    pub feather_px: f32,
    pub anti_alias: bool,
}

impl Default for SelectionToolOptions {
    fn default() -> Self {
        Self {
            mode: SelectionMode::Replace,
            feather_px: 0.0,
            anti_alias: true,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EditorUiIntent {
    Command(EditorCommand),
    OpenNewDocModal,
    OpenCanvasSizeModal,
    OpenGridOptionsModal,
    OpenNewGuideModal,
    OpenFeatherSelectionModal,
    OpenFileDialog,
    ImportLayerDialog,
    SaveDialog,
    SaveAsDialog,
    ExportDialog,
    RequestCloseDocument {
        doc_id: DocumentId,
    },
    RequestCloseOtherDocuments {
        keep_doc_id: DocumentId,
    },
    RequestCloseAllDocuments,
    DuplicateDocumentRequested {
        doc_id: Option<DocumentId>,
    },
    OpenSettingsDialog,
    ResetPanelLayout,
    ToggleFullscreen,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActualSize,
    CopyLayerRequested,
    CopyMergedRequested,
    CutLayerRequested,
    PasteClipboardRequested {
        at_doc_pos: Option<[i32; 2]>,
    },
    PasteImageDirect {
        width: u32,
        height: u32,
        rgba8: Vec<u8>,
    },
    NewDocumentFromClipboardRequested,
    ExpandCanvasToFitLayer {
        layer_id: LayerId,
    },
    DismissPasteOptions,
    OpenInViewerRequested,
    RevealInManagerRequested,
    OpenColorPicker(ColorPickerTarget),
    StartRenameLayer(LayerId, String),
    QuitApp,
    Notice(String),
}
