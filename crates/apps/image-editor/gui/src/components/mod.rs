//! App-local UI components for `photon-image-editor` built directly on `comp-egui-kit`.

pub mod canvas_stage;
pub mod doc_tabs;
pub mod right_panels;
pub mod settings_dialog;
pub mod status_bar;
pub mod tool_rail;
pub mod top_bar;

use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use editor_protocol::{EditorCommand, LayerId};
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
    semantics.push(ViewportSemanticNode {
        id: id.into(),
        role: role.into(),
        label: label.into(),
        rect: Some(rect),
        enabled: true,
        selected,
        visible: true,
        value: None,
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorMenuKind {
    File,
    Edit,
    Layer,
    View,
    Window,
    Help,
    Appearance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPickerTarget {
    Foreground,
    Background,
    CanvasBgCustom,
}

#[derive(Debug, Clone)]
pub enum EditorUiIntent {
    Command(EditorCommand),
    OpenNewDocModal,
    OpenFileDialog,
    ImportLayerDialog,
    SaveDialog,
    SaveAsDialog,
    ExportDialog,
    OpenSettingsDialog,
    ResetPanelLayout,
    ToggleFullscreen,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActualSize,
    OpenColorPicker(ColorPickerTarget),
    StartRenameLayer(LayerId, String),
    QuitApp,
    Notice(String),
}
