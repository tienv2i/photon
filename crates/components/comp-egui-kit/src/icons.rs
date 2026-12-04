//! Crisp, DPI-independent vector icons painted directly with `egui::Painter`.
//!
//! Eliminates font-glyph tofu (`▯`) across minimal Linux containers, GNOME, KDE, and Windows.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::{
    Color32, ColorImage, Context, CornerRadius, Id, Painter, Pos2, Rect, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    ImageFile,
    OpenFile,
    FolderOpen,
    Refresh,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    ChevronDown,
    ZoomIn,
    ZoomOut,
    ActualSize,
    FitView,
    Fullscreen,
    FullscreenExit,
    RotateLeft,
    RotateRight,
    ResetRotate,
    FlipHorizontal,
    FlipVertical,
    ColorTune,
    MoreHorizontal,
    Copy,
    CopyPath,
    ExternalOpen,
    CopyTo,
    MoveTo,
    Trash,
    DeleteForever,
    Filmstrip,
    ViewSingle,
    ViewDual,
    ViewManhwa,
    Sliders,
    Settings,
    Info,
    Pin,
    PinOff,
    FloatPanel,
    DockPanel,
    Separator,
    ViewGrid,
    ViewList,
    ViewTable,
    Search,
    Eye,
    Star,
    Folder,
    FolderPlus,
    SortAsc,
    SortDesc,
    Rename,
    Paste,
    Duplicate,
    Viewer,
    ArrowLeft,
    ArrowUp,
    ArrowDown,
    ArrowToTop,
    ArrowToBottom,
    Check,
    Close,
    NewFile,
    Save,
    Export,
    Undo,
    Redo,
    Layers,
    History,
    Move,
    Hand,
    Brush,
    Eraser,
    SelectRect,
    Crop,
    Eyedropper,
    Text,
    Shape,
    ShapeRect,
    ShapeEllipse,
    ShapePolygon,
    ShapeStar,
    ShapeLine,
    PaintBucket,
    Gradient,
    Liquify,
    EyeOff,
    Lock,
    Unlock,
    Plus,
    Mask,
    Grid,
    Ruler,
    Guides,
    SwapColors,
    Edit,
    Print,
    Resize,
    Magnet,
    SelectEllipse,
    Lasso,
    PolyLasso,
    MagneticLasso,
    MagicWand,
    PenTool,
    DirectSelect,
    ObjectSelect,
    FreeTransform,
    SunContrast,
    Exposure,
    Curves,
    Histogram,
    Sparkles,
    Blur,
    Sharpen,
    Noise,
    Mosaic,
    AlignLeft,
    AlignCenterH,
    AlignRight,
    AlignTop,
    AlignCenterV,
    AlignBottom,
    DistributeH,
    DistributeV,
}

impl Icon {
    /// Crisp `24×24` monochrome Lucide-style SVG source (`stroke="#ffffff"` for lossless tinting).
    pub const fn svg_source(self) -> &'static str {
        match self {
            Self::ImageFile => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21"/></svg>"##
            }
            Self::OpenFile => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><circle cx="10" cy="12.5" r="1.5"/><path d="m20 17-2-2a2 2 0 0 0-2.8 0L9 21"/></svg>"##
            }
            Self::FolderOpen => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/></svg>"##
            }
            Self::Refresh => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>"##
            }
            Self::ChevronLeft => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></svg>"##
            }
            Self::ChevronRight => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"##
            }
            Self::ChevronUp => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m18 15-6-6-6 6"/></svg>"##
            }
            Self::ChevronDown => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"##
            }
            Self::ZoomIn => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/><path d="M11 8v6M8 11h6"/></svg>"##
            }
            Self::ZoomOut => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/><path d="M8 11h6"/></svg>"##
            }
            Self::ActualSize => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M8 9v6M12 10h.01M12 14h.01M16 9v6"/></svg>"##
            }
            Self::FitView => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><rect x="7" y="8" width="10" height="8" rx="1"/></svg>"##
            }
            Self::Fullscreen => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3M16 21h3a2 2 0 0 0 2-2v-3"/></svg>"##
            }
            Self::FullscreenExit => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3v3a2 2 0 0 1-2 2H3M21 8h-3a2 2 0 0 1-2-2V3M3 16h3a2 2 0 0 1 2 2v3M16 21v-3a2 2 0 0 1 2-2h3"/></svg>"##
            }
            Self::RotateLeft => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/></svg>"##
            }
            Self::RotateRight => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/></svg>"##
            }
            Self::ResetRotate => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/></svg>"##
            }
            Self::FlipHorizontal => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v18M8 7l-5 5 5 5V7ZM16 7l5 5-5 5V7Z"/></svg>"##
            }
            Self::FlipVertical => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12h18M7 8l5-5 5 5H7ZM7 16l5 5 5-5H7Z"/></svg>"##
            }
            Self::ColorTune => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><circle cx="8.5" cy="10" r="1.2"/><circle cx="12" cy="8" r="1.2"/><circle cx="15.5" cy="10" r="1.2"/><circle cx="9.5" cy="14.5" r="1.2"/></svg>"##
            }
            Self::MoreHorizontal => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#ffffff" stroke="#ffffff" stroke-width="1.5"><circle cx="12" cy="12" r="1.3"/><circle cx="19" cy="12" r="1.3"/><circle cx="5" cy="12" r="1.3"/></svg>"##
            }
            Self::Copy => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>"##
            }
            Self::CopyPath => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>"##
            }
            Self::ExternalOpen => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></svg>"##
            }
            Self::CopyTo => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m17 8-5-5-5 5"/><path d="M12 3v12"/></svg>"##
            }
            Self::MoveTo => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><path d="m12 11 4 3-4 3M8 14h8"/></svg>"##
            }
            Self::Trash | Self::DeleteForever => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M10 11v6M14 11v6"/></svg>"##
            }
            Self::Filmstrip => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="4" width="20" height="16" rx="2"/><path d="M7 4v16M17 4v16M2 10h5M17 10h5M2 14h5M17 14h5"/></svg>"##
            }
            Self::ViewSingle => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="4" width="16" height="16" rx="2"/></svg>"##
            }
            Self::ViewDual => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="8" height="16" rx="1.5"/><rect x="13" y="4" width="8" height="16" rx="1.5"/></svg>"##
            }
            Self::ViewManhwa => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="3" width="12" height="7.5" rx="1.5"/><rect x="6" y="13.5" width="12" height="7.5" rx="1.5"/></svg>"##
            }
            Self::Sliders => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6"/></svg>"##
            }
            Self::Settings => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.82 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z"/></svg>"##
            }
            Self::Info => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/></svg>"##
            }
            Self::Pin => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1Z"/></svg>"##
            }
            Self::PinOff => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"/><path d="M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89"/><path d="m2 2 20 20"/><path d="M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"/></svg>"##
            }
            Self::ViewGrid => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/></svg>"##
            }
            Self::ViewList => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/></svg>"##
            }
            Self::ViewTable => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 10h18M3 15h18M9 10v10"/></svg>"##
            }
            Self::Search => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>"##
            }
            Self::Eye => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/></svg>"##
            }
            Self::Star => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#ffffff" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/></svg>"##
            }
            Self::Folder => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>"##
            }
            Self::FolderPlus => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><path d="M12 10v6M9 13h6"/></svg>"##
            }
            Self::SortAsc => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m3 8 4-4 4 4M7 4v16M11 12h4M11 16h7M11 20h10"/></svg>"##
            }
            Self::SortDesc => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m3 16 4 4 4-4M7 20V4M11 4h10M11 8h7M11 12h4"/></svg>"##
            }
            Self::Rename => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg>"##
            }
            Self::Paste => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><path d="M9 12h6M9 16h4"/></svg>"##
            }
            Self::Duplicate => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="8" y="8" width="12" height="12" rx="2"/><path d="M4 16V6a2 2 0 0 1 2-2h10"/><path d="M14 11v6M11 14h6"/></svg>"##
            }
            Self::Viewer => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><polygon points="10 9 16 12 10 15 10 9"/></svg>"##
            }
            Self::ArrowLeft => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M19 12H5"/><path d="m12 19-7-7 7-7"/></svg>"##
            }
            Self::ArrowUp => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 19V5"/><path d="m5 12 7-7 7 7"/></svg>"##
            }
            Self::ArrowDown => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14"/><path d="m19 12-7 7-7-7"/></svg>"##
            }
            Self::ArrowToTop => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 4h14"/><path d="M12 20V8"/><path d="m6 14 6-6 6 6"/></svg>"##
            }
            Self::ArrowToBottom => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 20h14"/><path d="M12 4v12"/><path d="m6 10 6 6 6-6"/></svg>"##
            }
            Self::Check => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"##
            }
            Self::Close => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12"/></svg>"##
            }
            Self::FloatPanel => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/></svg>"##
            }
            Self::DockPanel => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/></svg>"##
            }
            Self::Separator => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round"><path d="M12 4v16"/></svg>"##
            }
            Self::NewFile => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M12 11v6M9 14h6"/></svg>"##
            }
            Self::Save => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2Z"/><path d="M17 21v-8H7v8M7 3v5h8"/></svg>"##
            }
            Self::Export => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m17 8-5-5-5 5"/><path d="M12 3v12"/></svg>"##
            }
            Self::Undo => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7v6h6"/><path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"/></svg>"##
            }
            Self::Redo => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 7v6h-6"/><path d="M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3L21 13"/></svg>"##
            }
            Self::Layers => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 12 12 17 22 12"/><polyline points="2 17 12 22 22 17"/></svg>"##
            }
            Self::History => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/></svg>"##
            }
            Self::Move => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 9l-3 3 3 3M9 5l3-3 3 3M15 19l-3 3-3-3M19 9l3 3-3 3M2 12h20M12 2v20"/></svg>"##
            }
            Self::Hand => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M18 11V6a2 2 0 0 0-4 0v4"/><path d="M14 10V4a2 2 0 0 0-4 0v6"/><path d="M10 10.5V6a2 2 0 0 0-4 0v8"/><path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2a8 8 0 0 1-6.7-3.6L3.6 15a2 2 0 0 1 3.2-2.4L8 14"/></svg>"##
            }
            Self::Brush => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m9.06 11.9 8.07-8.06a2.85 2.85 0 1 1 4.03 4.03l-8.06 8.08"/><path d="M7.07 14.94c-1.66 0-3 1.35-3 3.02 0 1.33-2.5 1.52-2 2.02 1.08 1.1 2.49 2.02 4 2.02 2.2 0 4-1.8 4-4.04a3.01 3.01 0 0 0-3-3.02Z"/></svg>"##
            }
            Self::Eraser => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m7 21-4.3-4.3a2 2 0 0 1 0-2.8L13.1 3.5a2 2 0 0 1 2.8 0l5.6 5.6a2 2 0 0 1 0 2.8L12.4 21H7Z"/><path d="M22 21H7"/><path d="m5 11 9 9"/></svg>"##
            }
            Self::SelectRect => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3a2 2 0 0 0-2 2M19 3a2 2 0 0 1 2 2M21 19a2 2 0 0 1-2 2M5 21a2 2 0 0 1-2-2M9 3h2M13 3h2M9 21h2M13 21h2M3 9v2M3 13v2M21 9v2M21 13v2"/></svg>"##
            }
            Self::Crop => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 2v14a2 2 0 0 0 2 2h14"/><path d="M18 22V8a2 2 0 0 0-2-2H2"/></svg>"##
            }
            Self::Eyedropper => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m2 22 1-1h3l9-9"/><path d="M3 21v-3l9-9"/><path d="m15 6 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4Z"/></svg>"##
            }
            Self::Text => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 7 4 4 20 4 20 7"/><line x1="9" x2="15" y1="20" y2="20"/><line x1="12" x2="12" y1="4" y2="20"/></svg>"##
            }
            Self::Shape => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="10" height="10" rx="1.5"/><circle cx="15" cy="15" r="6"/></svg>"##
            }
            Self::ShapeRect => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="5" width="16" height="14" rx="2"/></svg>"##
            }
            Self::ShapeEllipse => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="12" rx="8" ry="7"/></svg>"##
            }
            Self::ShapePolygon => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 7.8 4.5v9L12 21l-7.8-4.5v-9Z"/></svg>"##
            }
            Self::ShapeStar => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 2.7 5.6 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1-4.4-4.3 6.1-.9Z"/></svg>"##
            }
            Self::ShapeLine => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 19 19 5"/><circle cx="5" cy="19" r="1.6"/><circle cx="19" cy="5" r="1.6"/></svg>"##
            }
            Self::PaintBucket => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m19 11-8-8-8.6 8.6a2 2 0 0 0 0 2.8l5.2 5.2c.8.8 2 .8 2.8 0L19 11Z"/><path d="m5 2 5 5"/><path d="M2 13h15"/><path d="M22 20a2 2 0 1 1-4 0c0-1.6 1.7-2.4 2-4 .3 1.6 2 2.4 2 4Z"/></svg>"##
            }
            Self::Gradient => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><rect x="3" y="3" width="6" height="18" rx="1" fill="#ffffff" fill-opacity="0.75" stroke="none"/><rect x="9" y="3" width="5" height="18" fill="#ffffff" fill-opacity="0.35" stroke="none"/><path d="M14 5v14M17.5 6.5v11"/></svg>"##
            }
            Self::Liquify => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3c-2.5 3.5-6 6.5-6 10a6 6 0 0 0 12 0c0-3.5-3.5-6.5-6-10Z"/><path d="M9.5 14.5c.8 1.2 2 1.8 3.5 1.5"/></svg>"##
            }
            Self::EyeOff => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9.88 9.88a3 3 0 1 0 4.24 4.24"/><path d="M10.73 5.08A10.43 10.43 0 0 1 12 5c7 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68"/><path d="M6.61 6.61A13.52 13.52 0 0 0 2 12s3 7 10 7a9.74 9.74 0 0 0 5.39-1.61"/><line x1="2" x2="22" y1="2" y2="22"/></svg>"##
            }
            Self::Lock => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>"##
            }
            Self::Unlock => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 9.9-1"/></svg>"##
            }
            Self::Plus => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>"##
            }
            Self::Mask => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="12" cy="12" r="4.5"/></svg>"##
            }
            Self::Grid => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 9h18M3 15h18M9 3v18M15 3v18"/></svg>"##
            }
            Self::Ruler => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="6" width="18" height="12" rx="1.5"/><path d="M7 6v4M11 6v3M15 6v4M19 6v3"/></svg>"##
            }
            Self::Guides => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8h18M8 3v18"/><circle cx="8" cy="8" r="2"/></svg>"##
            }
            Self::SwapColors => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m16 3 4 4-4 4"/><path d="M20 7H9a4 4 0 0 0-4 4v1"/><path d="m8 21-4-4 4-4"/><path d="M4 17h11a4 4 0 0 0 4-4v-1"/></svg>"##
            }
            Self::Edit => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z"/></svg>"##
            }
            Self::Print => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9V3h12v6"/><path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2"/><rect x="6" y="14" width="12" height="8" rx="1"/></svg>"##
            }
            Self::Resize => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 3 3 21"/><path d="M21 3h-6"/><path d="M21 3v6"/><path d="M3 21h6"/><path d="M3 21v-6"/></svg>"##
            }
            Self::Magnet => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 15V5a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v10a2 2 0 0 0 4 0V5a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v10a6 6 0 0 1-12 0Z"/><path d="M6 9h4"/><path d="M14 9h4"/></svg>"##
            }
            Self::SelectEllipse => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" stroke-dasharray="3.2 2.8"><ellipse cx="12" cy="12" rx="9" ry="7.5"/></svg>"##
            }
            Self::Lasso => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M7 22a5 5 0 0 1-2-4"/><path d="M3.3 14A6.8 6.8 0 0 1 2 10c0-4.4 4.5-8 10-8s10 3.6 10 8-4.5 8-10 8a12 12 0 0 1-5-1"/><circle cx="5" cy="16" r="2"/></svg>"##
            }
            Self::PolyLasso => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="5 4 19 6 21 15 11 19 3 13"/><circle cx="5" cy="4" r="1.2" fill="#ffffff"/><circle cx="19" cy="6" r="1.2" fill="#ffffff"/><circle cx="21" cy="15" r="1.2" fill="#ffffff"/><circle cx="11" cy="19" r="1.2" fill="#ffffff"/><circle cx="3" cy="13" r="1.2" fill="#ffffff"/></svg>"##
            }
            Self::MagneticLasso => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 13a7.5 6 0 1 1 15-1"/><circle cx="5.5" cy="15.5" r="1.8"/><path d="M13 15v4a3 3 0 0 0 6 0v-4"/><path d="M13 16.5h2M17 16.5h2"/></svg>"##
            }
            Self::MagicWand => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m3 21 11-11"/><path d="m14 10 2 2"/><path d="M15 4V2M15 16v-2M8 9h2M20 9h2M17.8 11.8 19 13M17.8 6.2 19 5M12.2 6.2 11 5"/></svg>"##
            }
            Self::PenTool => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m12 19 7-7 3 3-7 7-3-3Z"/><path d="m18 13-1.5-7.5L2 2l3.5 14.5L13 18l5-5Z"/><path d="m2 2 7.586 7.586"/><circle cx="11" cy="11" r="2"/></svg>"##
            }
            Self::DirectSelect => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3l14 9-6.5 1.8L9.5 20 5 3Z"/></svg>"##
            }
            Self::ObjectSelect => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#ffffff" stroke="#ffffff" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3l14 9-6.5 1.8L9.5 20 5 3Z"/></svg>"##
            }
            Self::FreeTransform => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="6" width="12" height="12" stroke-dasharray="2.5 2"/><rect x="3" y="3" width="4" height="4" rx="0.6" fill="#ffffff"/><rect x="17" y="3" width="4" height="4" rx="0.6" fill="#ffffff"/><rect x="3" y="17" width="4" height="4" rx="0.6" fill="#ffffff"/><rect x="17" y="17" width="4" height="4" rx="0.6" fill="#ffffff"/></svg>"##
            }
            Self::SunContrast => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 1 0 18Z" fill="#ffffff"/></svg>"##
            }
            Self::Exposure => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="M20 4 4 20"/><path d="M7.5 6.5v4M5.5 8.5h4"/><path d="M14.5 16.5h4"/></svg>"##
            }
            Self::Curves => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="M4 20C9 20 8 12 12 12s3-8 8-8"/><circle cx="9" cy="15" r="1.4" fill="#ffffff"/><circle cx="15" cy="9" r="1.4" fill="#ffffff"/></svg>"##
            }
            Self::Histogram => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 20h18"/><path d="M5 20v-4M8 20v-9M11 20V6M14 20v-11M17 20v-7M20 20v-3"/></svg>"##
            }
            Self::Sparkles => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z"/><path d="M5 3v4M3 5h4"/></svg>"##
            }
            Self::Blur => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.69 6.34 8.34a8 8 0 1 0 11.32 0Z"/><path d="M8.5 14.5a3.5 3.5 0 0 0 3.5 3.5" opacity="0.7"/></svg>"##
            }
            Self::Sharpen => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 20 3 20"/><path d="M12 3v17" opacity="0.65"/></svg>"##
            }
            Self::Noise => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#ffffff" stroke="none"><circle cx="5" cy="5" r="1.4"/><circle cx="11" cy="4" r="1.1"/><circle cx="18" cy="6" r="1.5"/><circle cx="8" cy="10" r="1.6"/><circle cx="15" cy="11" r="1.2"/><circle cx="20" cy="13" r="1.4"/><circle cx="4" cy="14" r="1.3"/><circle cx="11" cy="16" r="1.5"/><circle cx="17" cy="18" r="1.2"/><circle cx="6" cy="20" r="1.4"/><circle cx="13" cy="20" r="1.1"/></svg>"##
            }
            Self::Mosaic => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="6" height="6" fill="#ffffff" fill-opacity="0.8"/><rect x="9" y="3" width="6" height="6" fill="#ffffff" fill-opacity="0.3"/><rect x="15" y="3" width="6" height="6"/><rect x="3" y="9" width="6" height="6" fill="#ffffff" fill-opacity="0.35"/><rect x="9" y="9" width="6" height="6" fill="#ffffff" fill-opacity="0.85"/><rect x="15" y="9" width="6" height="6" fill="#ffffff" fill-opacity="0.45"/><rect x="3" y="15" width="6" height="6"/><rect x="9" y="15" width="6" height="6" fill="#ffffff" fill-opacity="0.3"/><rect x="15" y="15" width="6" height="6" fill="#ffffff" fill-opacity="0.75"/></svg>"##
            }
            Self::AlignLeft => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 3v18"/><rect x="8" y="6" width="12" height="4" rx="1"/><rect x="8" y="14" width="8" height="4" rx="1"/></svg>"##
            }
            Self::AlignCenterH => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v18"/><rect x="5" y="6" width="14" height="4" rx="1"/><rect x="7" y="14" width="10" height="4" rx="1"/></svg>"##
            }
            Self::AlignRight => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20 3v18"/><rect x="4" y="6" width="12" height="4" rx="1"/><rect x="8" y="14" width="8" height="4" rx="1"/></svg>"##
            }
            Self::AlignTop => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 4h18"/><rect x="6" y="8" width="4" height="12" rx="1"/><rect x="14" y="8" width="4" height="8" rx="1"/></svg>"##
            }
            Self::AlignCenterV => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12h18"/><rect x="6" y="5" width="4" height="14" rx="1"/><rect x="14" y="7" width="4" height="10" rx="1"/></svg>"##
            }
            Self::AlignBottom => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 20h18"/><rect x="6" y="4" width="4" height="12" rx="1"/><rect x="14" y="8" width="4" height="8" rx="1"/></svg>"##
            }
            Self::DistributeH => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 3v18M20 3v18"/><rect x="9" y="6" width="6" height="12" rx="1"/></svg>"##
            }
            Self::DistributeV => {
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 4h18M3 20h18"/><rect x="6" y="9" width="12" height="6" rx="1"/></svg>"##
            }
        }
    }

    /// Resolve a declarative manifest/UI icon token into a built-in vector [`Icon`].
    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "info" => Some(Self::Info),
            "search" => Some(Self::Search),
            "sliders" => Some(Self::Sliders),
            "settings" => Some(Self::Settings),
            "color_tune" | "sparkles" => Some(Self::ColorTune),
            "edit" => Some(Self::Edit),
            "layers" => Some(Self::Layers),
            "star" => Some(Self::Star),
            "select_rect" => Some(Self::SelectRect),
            "crop" => Some(Self::Crop),
            "brush" => Some(Self::Brush),
            "eraser" => Some(Self::Eraser),
            "text" => Some(Self::Text),
            "shape" => Some(Self::Shape),
            "paint_bucket" => Some(Self::PaintBucket),
            "gradient" => Some(Self::Gradient),
            "liquify" => Some(Self::Liquify),
            "export" => Some(Self::Export),
            "external_open" => Some(Self::ExternalOpen),
            "eye" => Some(Self::Eye),
            "eye_off" => Some(Self::EyeOff),
            "refresh" => Some(Self::Refresh),
            "copy" => Some(Self::Copy),
            "folder" => Some(Self::Folder),
            "image" => Some(Self::ImageFile),
            "hand" => Some(Self::Hand),
            "trash" => Some(Self::Trash),
            "plus" => Some(Self::Plus),
            _ => None,
        }
    }
}

fn svg_icon_pref_id() -> Id {
    Id::unique("photon_kit_use_svg_icons")
}

fn svg_atlas_id() -> Id {
    Id::unique("photon_kit_svg_icon_atlas")
}

/// Enable or disable crisp `24×24` SVG icon rasterization globally on `ctx`.
pub fn set_use_svg_icons(ctx: &Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(svg_icon_pref_id(), enabled));
}

pub fn use_svg_icons(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(svg_icon_pref_id()).unwrap_or(false))
}

fn render_svg_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) -> bool {
    let ctx = painter.ctx();
    let side = rect.width().min(rect.height()).max(8.0);
    let r = Rect::from_center_size(rect.center(), Vec2::splat(side));
    let px = ((side * ctx.pixels_per_point()).round() as u32).clamp(16, 96);

    let atlas: Arc<Mutex<HashMap<(Icon, u32), TextureHandle>>> = ctx.data_mut(|d| {
        if let Some(existing) =
            d.get_temp::<Arc<Mutex<HashMap<(Icon, u32), TextureHandle>>>>(svg_atlas_id())
        {
            existing
        } else {
            let map = Arc::new(Mutex::new(HashMap::new()));
            d.insert_temp(svg_atlas_id(), map.clone());
            map
        }
    });

    if let Ok(mut map) = atlas.lock() {
        let key = (icon, px);
        if let std::collections::hash_map::Entry::Vacant(entry) = map.entry(key) {
            let opts = usvg::Options::default();
            if let Ok(tree) = usvg::Tree::from_str(icon.svg_source(), &opts)
                && let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(px, px)
            {
                let tree_sz = tree.size();
                let sx = (px as f32) / tree_sz.width().max(1.0);
                let sy = (px as f32) / tree_sz.height().max(1.0);
                resvg::render(
                    &tree,
                    resvg::tiny_skia::Transform::from_scale(sx, sy),
                    &mut pixmap.as_mut(),
                );
                let img =
                    ColorImage::from_rgba_premultiplied([px as usize, px as usize], pixmap.data());
                let tex = ctx.load_texture(
                    format!("photon-svg-icon-{icon:?}-{px}"),
                    img,
                    TextureOptions::LINEAR,
                );
                entry.insert(tex);
            }
        }
        if let Some(tex) = map.get(&key) {
            painter.image(
                tex.id(),
                r,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                color,
            );
            return true;
        }
    }
    false
}

pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    if use_svg_icons(painter.ctx()) && render_svg_icon(painter, rect, icon, color) {
        return;
    }
    paint_icon_painter(painter, rect, icon, color);
}

pub fn paint_icon_painter(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height()).max(8.0);
    let r = Rect::from_center_size(rect.center(), Vec2::splat(side));
    let stroke_w = (side * 0.11).clamp(1.3, 2.2);
    let stroke = Stroke::new(stroke_w, color);
    let c = r.center();

    match icon {
        Icon::ImageFile => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.16),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
            painter.circle_filled(
                Pos2::new(
                    box_r.left() + box_r.width() * 0.30,
                    box_r.top() + box_r.height() * 0.32,
                ),
                side * 0.075,
                color,
            );
            let y_base = box_r.bottom() - box_r.height() * 0.18;
            let p1 = Pos2::new(box_r.left() + box_r.width() * 0.14, y_base);
            let p2 = Pos2::new(
                box_r.left() + box_r.width() * 0.44,
                box_r.top() + box_r.height() * 0.48,
            );
            let p3 = Pos2::new(
                box_r.left() + box_r.width() * 0.62,
                box_r.top() + box_r.height() * 0.68,
            );
            let p4 = Pos2::new(
                box_r.left() + box_r.width() * 0.76,
                box_r.top() + box_r.height() * 0.54,
            );
            let p5 = Pos2::new(box_r.right() - box_r.width() * 0.12, y_base);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
            painter.line_segment([p3, p4], stroke);
            painter.line_segment([p4, p5], stroke);
        }
        Icon::OpenFile => {
            let lx = r.left() + side * 0.20;
            let rx = r.right() - side * 0.20;
            let ty = r.top() + side * 0.12;
            let by = r.bottom() - side * 0.12;
            let fold = side * 0.22;
            // Upright file outline with top-right folded dog-ear corner
            painter.line_segment([Pos2::new(lx, by), Pos2::new(lx, ty)], stroke);
            painter.line_segment([Pos2::new(lx, ty), Pos2::new(rx - fold, ty)], stroke);
            painter.line_segment([Pos2::new(rx - fold, ty), Pos2::new(rx, ty + fold)], stroke);
            painter.line_segment([Pos2::new(rx, ty + fold), Pos2::new(rx, by)], stroke);
            painter.line_segment([Pos2::new(rx, by), Pos2::new(lx, by)], stroke);
            painter.line_segment(
                [Pos2::new(rx - fold, ty), Pos2::new(rx - fold, ty + fold)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(rx - fold, ty + fold), Pos2::new(rx, ty + fold)],
                stroke,
            );
            // Photo mountain line inside sheet
            painter.line_segment(
                [
                    Pos2::new(lx + side * 0.10, by - side * 0.14),
                    Pos2::new(c.x - side * 0.02, c.y + side * 0.06),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - side * 0.02, c.y + side * 0.06),
                    Pos2::new(rx - side * 0.10, by - side * 0.14),
                ],
                stroke,
            );
        }
        Icon::ChevronLeft => {
            let dx = side * 0.18;
            let dy = side * 0.30;
            let p_top = Pos2::new(c.x + dx, c.y - dy);
            let p_mid = Pos2::new(c.x - dx, c.y);
            let p_bot = Pos2::new(c.x + dx, c.y + dy);
            painter.line_segment([p_top, p_mid], stroke);
            painter.line_segment([p_mid, p_bot], stroke);
        }
        Icon::ChevronRight => {
            let dx = side * 0.18;
            let dy = side * 0.30;
            let p_top = Pos2::new(c.x - dx, c.y - dy);
            let p_mid = Pos2::new(c.x + dx, c.y);
            let p_bot = Pos2::new(c.x - dx, c.y + dy);
            painter.line_segment([p_top, p_mid], stroke);
            painter.line_segment([p_mid, p_bot], stroke);
        }
        Icon::ChevronUp => {
            let dx = side * 0.30;
            let dy = side * 0.18;
            let p_left = Pos2::new(c.x - dx, c.y + dy);
            let p_mid = Pos2::new(c.x, c.y - dy);
            let p_right = Pos2::new(c.x + dx, c.y + dy);
            painter.line_segment([p_left, p_mid], stroke);
            painter.line_segment([p_mid, p_right], stroke);
        }
        Icon::ChevronDown => {
            let dx = side * 0.30;
            let dy = side * 0.18;
            let p_left = Pos2::new(c.x - dx, c.y - dy);
            let p_mid = Pos2::new(c.x, c.y + dy);
            let p_right = Pos2::new(c.x + dx, c.y - dy);
            painter.line_segment([p_left, p_mid], stroke);
            painter.line_segment([p_mid, p_right], stroke);
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            let rad = side * 0.26;
            let lens_c = Pos2::new(c.x - side * 0.06, c.y - side * 0.06);
            painter.circle_stroke(lens_c, rad, stroke);
            let h_start = lens_c + Vec2::splat(rad * 0.72);
            let h_end = Pos2::new(c.x + side * 0.34, c.y + side * 0.34);
            painter.line_segment([h_start, h_end], stroke);
            let bar = rad * 0.52;
            painter.line_segment(
                [
                    Pos2::new(lens_c.x - bar, lens_c.y),
                    Pos2::new(lens_c.x + bar, lens_c.y),
                ],
                stroke,
            );
            if icon == Icon::ZoomIn {
                painter.line_segment(
                    [
                        Pos2::new(lens_c.x, lens_c.y - bar),
                        Pos2::new(lens_c.x, lens_c.y + bar),
                    ],
                    stroke,
                );
            }
        }
        Icon::ActualSize => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.22),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.22),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
            let h = side * 0.26;
            let lx = c.x - side * 0.17;
            let rx = c.x + side * 0.17;
            painter.line_segment(
                [Pos2::new(lx, c.y - h * 0.5), Pos2::new(lx, c.y + h * 0.5)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(rx, c.y - h * 0.5), Pos2::new(rx, c.y + h * 0.5)],
                stroke,
            );
            painter.circle_filled(Pos2::new(c.x, c.y - side * 0.06), stroke_w * 0.65, color);
            painter.circle_filled(Pos2::new(c.x, c.y + side * 0.06), stroke_w * 0.65, color);
        }
        Icon::FitView => {
            let m = side * 0.16;
            let arm = side * 0.20;
            let box_r = r.shrink(m);
            // Four corner brackets
            let tl = box_r.left_top();
            let tr = box_r.right_top();
            let bl = box_r.left_bottom();
            let br = box_r.right_bottom();
            painter.line_segment([tl, Pos2::new(tl.x + arm, tl.y)], stroke);
            painter.line_segment([tl, Pos2::new(tl.x, tl.y + arm)], stroke);
            painter.line_segment([tr, Pos2::new(tr.x - arm, tr.y)], stroke);
            painter.line_segment([tr, Pos2::new(tr.x, tr.y + arm)], stroke);
            painter.line_segment([bl, Pos2::new(bl.x + arm, bl.y)], stroke);
            painter.line_segment([bl, Pos2::new(bl.x, bl.y - arm)], stroke);
            painter.line_segment([br, Pos2::new(br.x - arm, br.y)], stroke);
            painter.line_segment([br, Pos2::new(br.x, br.y - arm)], stroke);
        }
        Icon::Fullscreen => {
            let m = side * 0.14;
            let arm = side * 0.22;
            let b = r.shrink(m);
            let tl = b.left_top();
            let tr = b.right_top();
            let bl = b.left_bottom();
            let br = b.right_bottom();
            for (corner, sx, sy) in [
                (tl, 1.0, 1.0),
                (tr, -1.0, 1.0),
                (bl, 1.0, -1.0),
                (br, -1.0, -1.0),
            ] {
                painter.line_segment([corner, Pos2::new(corner.x + sx * arm, corner.y)], stroke);
                painter.line_segment([corner, Pos2::new(corner.x, corner.y + sy * arm)], stroke);
                painter.line_segment(
                    [
                        corner,
                        Pos2::new(corner.x + sx * arm * 0.9, corner.y + sy * arm * 0.9),
                    ],
                    stroke,
                );
            }
        }
        Icon::FullscreenExit => {
            let m = side * 0.28;
            let arm = side * 0.18;
            let b = r.shrink(m);
            let tl = b.left_top();
            let tr = b.right_top();
            let bl = b.left_bottom();
            let br = b.right_bottom();
            for (corner, sx, sy) in [
                (tl, -1.0, -1.0),
                (tr, 1.0, -1.0),
                (bl, -1.0, 1.0),
                (br, 1.0, 1.0),
            ] {
                painter.line_segment([corner, Pos2::new(corner.x + sx * arm, corner.y)], stroke);
                painter.line_segment([corner, Pos2::new(corner.x, corner.y + sy * arm)], stroke);
            }
        }
        Icon::RotateLeft | Icon::RotateRight => {
            let rad = side * 0.30;
            let steps = 16usize;
            let ccw = icon == Icon::RotateLeft;
            let (a0, a1) = if ccw {
                (
                    -std::f32::consts::FRAC_PI_4 * 3.0,
                    std::f32::consts::PI * 0.85,
                )
            } else {
                (-std::f32::consts::FRAC_PI_4, -std::f32::consts::PI * 1.85)
            };
            let pts: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let t = (i as f32) / (steps as f32);
                    let ang = a0 + (a1 - a0) * t;
                    Pos2::new(c.x + rad * ang.cos(), c.y + rad * ang.sin())
                })
                .collect();
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            let tip = pts[0];
            let aw = side * 0.14;
            if ccw {
                painter.line_segment([tip, Pos2::new(tip.x + aw, tip.y)], stroke);
                painter.line_segment([tip, Pos2::new(tip.x, tip.y - aw)], stroke);
            } else {
                painter.line_segment([tip, Pos2::new(tip.x - aw, tip.y)], stroke);
                painter.line_segment([tip, Pos2::new(tip.x, tip.y - aw)], stroke);
            }
        }
        Icon::ResetRotate => {
            let rad = side * 0.29;
            let steps = 16usize;
            let a0 = -std::f32::consts::FRAC_PI_2;
            let a1 = std::f32::consts::PI * 1.15;
            let pts: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let t = (i as f32) / (steps as f32);
                    let ang = a0 + (a1 - a0) * t;
                    Pos2::new(c.x + rad * ang.cos(), c.y + rad * ang.sin())
                })
                .collect();
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            let tip = pts[0];
            let aw = side * 0.13;
            painter.line_segment([tip, Pos2::new(tip.x - aw, tip.y - aw * 0.6)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x - aw * 0.6, tip.y + aw)], stroke);
            painter.circle_filled(c, side * 0.08, color);
        }
        Icon::FlipHorizontal => {
            // Dashed/solid vertical axis + mirrored left/right triangles
            painter.line_segment(
                [
                    Pos2::new(c.x, r.top() + side * 0.14),
                    Pos2::new(c.x, r.bottom() - side * 0.14),
                ],
                stroke,
            );
            let gap = side * 0.10;
            let dx = side * 0.30;
            let dy = side * 0.24;
            let l_pts = vec![
                Pos2::new(c.x - gap, c.y - dy),
                Pos2::new(c.x - gap - dx, c.y),
                Pos2::new(c.x - gap, c.y + dy),
            ];
            painter.add(egui::Shape::closed_line(l_pts, stroke));
            let r_pts = vec![
                Pos2::new(c.x + gap, c.y - dy),
                Pos2::new(c.x + gap + dx, c.y),
                Pos2::new(c.x + gap, c.y + dy),
            ];
            painter.add(egui::Shape::closed_line(r_pts, stroke));
        }
        Icon::FlipVertical => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.14, c.y),
                    Pos2::new(r.right() - side * 0.14, c.y),
                ],
                stroke,
            );
            let gap = side * 0.10;
            let dx = side * 0.24;
            let dy = side * 0.30;
            let t_pts = vec![
                Pos2::new(c.x - dx, c.y - gap),
                Pos2::new(c.x, c.y - gap - dy),
                Pos2::new(c.x + dx, c.y - gap),
            ];
            painter.add(egui::Shape::closed_line(t_pts, stroke));
            let b_pts = vec![
                Pos2::new(c.x - dx, c.y + gap),
                Pos2::new(c.x, c.y + gap + dy),
                Pos2::new(c.x + dx, c.y + gap),
            ];
            painter.add(egui::Shape::closed_line(b_pts, stroke));
        }
        Icon::ColorTune => {
            let rad = side * 0.34;
            painter.circle_stroke(c, rad, stroke);
            // Half-moon / contrast arc + gleam ray
            let rays = [
                (
                    Pos2::new(c.x, c.y - rad * 0.55),
                    Pos2::new(c.x, c.y + rad * 0.55),
                ),
                (
                    Pos2::new(c.x, c.y),
                    Pos2::new(c.x + rad * 0.72, c.y - rad * 0.42),
                ),
                (
                    Pos2::new(c.x, c.y + rad * 0.30),
                    Pos2::new(c.x + rad * 0.78, c.y + rad * 0.08),
                ),
            ];
            for (a, b) in rays {
                painter.line_segment([a, b], stroke);
            }
        }
        Icon::MoreHorizontal => {
            let dot_r = (side * 0.085).max(1.5);
            for dx in [-side * 0.28, 0.0, side * 0.28] {
                painter.circle_filled(Pos2::new(c.x + dx, c.y), dot_r, color);
            }
        }
        Icon::Copy => {
            let back = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.16, r.top() + side * 0.14),
                Pos2::new(r.right() - side * 0.28, r.bottom() - side * 0.28),
            );
            let front = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.30, r.top() + side * 0.28),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment([back.left_bottom(), back.left_top()], stroke);
            painter.line_segment([back.left_top(), back.right_top()], stroke);
        }
        Icon::CopyPath => {
            let w = side * 0.24;
            let h = side * 0.14;
            let left = Rect::from_center_size(Pos2::new(c.x - side * 0.12, c.y), Vec2::new(w, h));
            let right = Rect::from_center_size(Pos2::new(c.x + side * 0.12, c.y), Vec2::new(w, h));
            painter.rect_stroke(left, 3.0, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(right, 3.0, stroke, egui::StrokeKind::Middle);
        }
        Icon::ExternalOpen => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.16, r.top() + side * 0.26),
                Pos2::new(r.right() - side * 0.22, r.bottom() - side * 0.14),
            );
            painter.line_segment(
                [box_r.left_top(), Pos2::new(c.x + side * 0.04, box_r.top())],
                stroke,
            );
            painter.line_segment([box_r.left_top(), box_r.left_bottom()], stroke);
            painter.line_segment([box_r.left_bottom(), box_r.right_bottom()], stroke);
            painter.line_segment(
                [box_r.right_bottom(), Pos2::new(box_r.right(), c.y)],
                stroke,
            );
            let tip = Pos2::new(r.right() - side * 0.14, r.top() + side * 0.14);
            let aw = side * 0.18;
            painter.line_segment(
                [Pos2::new(c.x - side * 0.02, c.y + side * 0.04), tip],
                stroke,
            );
            painter.line_segment([tip, Pos2::new(tip.x - aw, tip.y)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x, tip.y + aw)], stroke);
        }
        Icon::CopyTo | Icon::MoveTo => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.34, r.top() + side * 0.20),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.20),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            let x0 = r.left() + side * 0.12;
            let x1 = r.left() + side * 0.56;
            let aw = side * 0.12;
            painter.line_segment([Pos2::new(x0, c.y), Pos2::new(x1, c.y)], stroke);
            painter.line_segment([Pos2::new(x1, c.y), Pos2::new(x1 - aw, c.y - aw)], stroke);
            painter.line_segment([Pos2::new(x1, c.y), Pos2::new(x1 - aw, c.y + aw)], stroke);
            if icon == Icon::CopyTo {
                painter.circle_filled(Pos2::new(x0, c.y - side * 0.18), stroke_w * 0.85, color);
            }
        }
        Icon::Trash | Icon::DeleteForever => {
            let top_y = r.top() + side * 0.26;
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.16, top_y),
                    Pos2::new(r.right() - side * 0.16, top_y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - side * 0.12, r.top() + side * 0.16),
                    Pos2::new(c.x + side * 0.12, r.top() + side * 0.16),
                ],
                stroke,
            );
            let can = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.24, top_y),
                Pos2::new(r.right() - side * 0.24, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(can, 1.5, stroke, egui::StrokeKind::Middle);
            if icon == Icon::DeleteForever {
                let d = side * 0.11;
                painter.line_segment(
                    [
                        Pos2::new(can.center().x - d, can.center().y - d),
                        Pos2::new(can.center().x + d, can.center().y + d),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        Pos2::new(can.center().x + d, can.center().y - d),
                        Pos2::new(can.center().x - d, can.center().y + d),
                    ],
                    stroke,
                );
            } else {
                painter.line_segment(
                    [
                        Pos2::new(can.center().x - side * 0.08, can.top() + side * 0.10),
                        Pos2::new(can.center().x - side * 0.08, can.bottom() - side * 0.10),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        Pos2::new(can.center().x + side * 0.08, can.top() + side * 0.10),
                        Pos2::new(can.center().x + side * 0.08, can.bottom() - side * 0.10),
                    ],
                    stroke,
                );
            }
        }
        Icon::FolderOpen => {
            let lx = r.left() + side * 0.12;
            let rx = r.right() - side * 0.12;
            let back_top = r.top() + side * 0.24;
            let tab_top = r.top() + side * 0.16;
            let bot = r.bottom() - side * 0.16;
            let flap_top = c.y - side * 0.02;
            // Back spine + folder tab + top edge
            painter.line_segment([Pos2::new(lx, bot), Pos2::new(lx, tab_top)], stroke);
            painter.line_segment(
                [Pos2::new(lx, tab_top), Pos2::new(lx + side * 0.28, tab_top)],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(lx + side * 0.28, tab_top),
                    Pos2::new(lx + side * 0.36, back_top),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(lx + side * 0.36, back_top),
                    Pos2::new(rx - side * 0.08, back_top),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(rx - side * 0.08, back_top),
                    Pos2::new(rx - side * 0.08, flap_top),
                ],
                stroke,
            );
            // Slanted open front flap
            let flap_left = lx + side * 0.14;
            painter.line_segment([Pos2::new(lx, bot), Pos2::new(flap_left, flap_top)], stroke);
            painter.line_segment(
                [Pos2::new(flap_left, flap_top), Pos2::new(rx, flap_top)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(rx, flap_top), Pos2::new(rx - side * 0.10, bot)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(rx - side * 0.10, bot), Pos2::new(lx, bot)],
                stroke,
            );
        }
        Icon::Filmstrip => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.12, r.top() + side * 0.24),
                Pos2::new(r.right() - side * 0.12, r.bottom() - side * 0.24),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
            let w = box_r.width();
            for frac in [0.33_f32, 0.67] {
                let x = box_r.left() + w * frac;
                painter.line_segment(
                    [Pos2::new(x, box_r.top()), Pos2::new(x, box_r.bottom())],
                    stroke,
                );
            }
        }
        Icon::ViewSingle => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.22, r.top() + side * 0.14),
                Pos2::new(r.right() - side * 0.22, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
        }
        Icon::ViewDual => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.10, r.top() + side * 0.18),
                Pos2::new(r.right() - side * 0.10, r.bottom() - side * 0.18),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [Pos2::new(c.x, box_r.top()), Pos2::new(c.x, box_r.bottom())],
                stroke,
            );
        }
        Icon::ViewManhwa => {
            let w = side * 0.44;
            let x0 = c.x - w * 0.5;
            let x1 = c.x + w * 0.5;
            let top_r = Rect::from_min_max(
                Pos2::new(x0, r.top() + side * 0.12),
                Pos2::new(x1, c.y - side * 0.06),
            );
            let bot_r = Rect::from_min_max(
                Pos2::new(x0, c.y + side * 0.06),
                Pos2::new(x1, r.bottom() - side * 0.12),
            );
            painter.rect_stroke(top_r, 1.5, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(bot_r, 1.5, stroke, egui::StrokeKind::Middle);
        }
        Icon::Sliders => {
            for (i, knob_t) in [0.30_f32, 0.70, 0.45].into_iter().enumerate() {
                let y = r.top() + side * (0.24 + (i as f32) * 0.26);
                let x0 = r.left() + side * 0.16;
                let x1 = r.right() - side * 0.16;
                painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], stroke);
                let kx = x0 + (x1 - x0) * knob_t;
                painter.circle_filled(Pos2::new(kx, y), side * 0.09, color);
            }
        }
        Icon::Settings => {
            let inner_r = side * 0.14;
            let ring_r = side * 0.27;
            let tooth_r = side * 0.38;
            painter.circle_stroke(c, inner_r, stroke);
            painter.circle_stroke(c, ring_r, stroke);
            for k in 0..8 {
                let ang = (k as f32) * std::f32::consts::FRAC_PI_4;
                let dir = Vec2::new(ang.cos(), ang.sin());
                painter.line_segment([c + dir * ring_r, c + dir * tooth_r], stroke);
            }
        }
        Icon::Info => {
            painter.circle_stroke(c, side * 0.36, stroke);
            painter.circle_filled(Pos2::new(c.x, c.y - side * 0.15), stroke_w * 0.85, color);
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - side * 0.02),
                    Pos2::new(c.x, c.y + side * 0.22),
                ],
                stroke,
            );
        }
        Icon::Pin => {
            let head_w = side * 0.24;
            let bar_w = side * 0.36;
            // Pin top cap
            painter.line_segment(
                [
                    Pos2::new(c.x - head_w, r.top() + side * 0.16),
                    Pos2::new(c.x + head_w, r.top() + side * 0.16),
                ],
                stroke,
            );
            // Stem tapering out to horizontal flange
            painter.line_segment(
                [
                    Pos2::new(c.x - head_w * 0.65, r.top() + side * 0.16),
                    Pos2::new(c.x - bar_w * 0.72, c.y + side * 0.08),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + head_w * 0.65, r.top() + side * 0.16),
                    Pos2::new(c.x + bar_w * 0.72, c.y + side * 0.08),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - bar_w, c.y + side * 0.08),
                    Pos2::new(c.x + bar_w, c.y + side * 0.08),
                ],
                stroke,
            );
            // Pin needle
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y + side * 0.08),
                    Pos2::new(c.x, r.bottom() - side * 0.12),
                ],
                stroke,
            );
        }
        Icon::Refresh => {
            let radius = side * 0.31;
            let steps = 18;
            let start_ang = -std::f32::consts::FRAC_PI_4;
            let sweep = std::f32::consts::PI * 1.55;
            let mut pts = Vec::with_capacity(steps + 1);
            for idx in 0..=steps {
                let ang = start_ang - sweep * (idx as f32 / steps as f32);
                pts.push(c + Vec2::new(ang.cos(), ang.sin()) * radius);
            }
            for win in pts.windows(2) {
                painter.line_segment([win[0], win[1]], stroke);
            }
            let tip = pts[0];
            let arr = side * 0.16;
            painter.line_segment([tip, tip + Vec2::new(-arr, -arr * 0.25)], stroke);
            painter.line_segment([tip, tip + Vec2::new(arr * 0.2, -arr)], stroke);
        }
        Icon::PinOff => {
            let head_w = side * 0.16;
            let bar_w = side * 0.23;
            painter.line_segment(
                [
                    Pos2::new(c.x - head_w, r.top() + side * 0.16),
                    Pos2::new(c.x + head_w, r.top() + side * 0.16),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - bar_w, c.y + side * 0.08),
                    Pos2::new(c.x + bar_w, c.y + side * 0.08),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y + side * 0.08),
                    Pos2::new(c.x, r.bottom() - side * 0.12),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, r.top() + side * 0.18),
                    Pos2::new(r.right() - side * 0.18, r.bottom() - side * 0.18),
                ],
                stroke,
            );
        }
        Icon::ViewGrid => {
            let g = side * 0.08;
            let cell = (side * 0.70 - g) * 0.5;
            let x0 = c.x - cell - g * 0.5;
            let y0 = c.y - cell - g * 0.5;
            for ry in 0..2 {
                for rx in 0..2 {
                    let bx = Rect::from_min_size(
                        Pos2::new(x0 + rx as f32 * (cell + g), y0 + ry as f32 * (cell + g)),
                        Vec2::splat(cell),
                    );
                    painter.rect_stroke(bx, 1.5, stroke, egui::StrokeKind::Middle);
                }
            }
        }
        Icon::ViewList => {
            let y_offsets = [-side * 0.22, 0.0, side * 0.22];
            for dy in y_offsets {
                let y = c.y + dy;
                painter.circle_filled(Pos2::new(r.left() + side * 0.20, y), stroke_w * 0.8, color);
                painter.line_segment(
                    [
                        Pos2::new(r.left() + side * 0.34, y),
                        Pos2::new(r.right() - side * 0.16, y),
                    ],
                    stroke,
                );
            }
        }
        Icon::ViewTable => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.18),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.18),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            let hy = box_r.top() + box_r.height() * 0.35;
            let my = box_r.top() + box_r.height() * 0.68;
            painter.line_segment(
                [Pos2::new(box_r.left(), hy), Pos2::new(box_r.right(), hy)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(box_r.left(), my), Pos2::new(box_r.right(), my)],
                stroke,
            );
            let vx = box_r.left() + box_r.width() * 0.45;
            painter.line_segment(
                [Pos2::new(vx, box_r.top()), Pos2::new(vx, box_r.bottom())],
                stroke,
            );
        }
        Icon::Search => {
            let rad = side * 0.25;
            let lens_c = Pos2::new(c.x - side * 0.07, c.y - side * 0.07);
            painter.circle_stroke(lens_c, rad, stroke);
            let h_start = lens_c + Vec2::splat(rad * 0.72);
            let h_end = Pos2::new(c.x + side * 0.34, c.y + side * 0.34);
            painter.line_segment([h_start, h_end], stroke);
        }
        Icon::Eye => {
            let rx = side * 0.36;
            let ry = side * 0.20;
            let p_l = Pos2::new(c.x - rx, c.y);
            let p_r = Pos2::new(c.x + rx, c.y);
            let p_t = Pos2::new(c.x, c.y - ry);
            let p_b = Pos2::new(c.x, c.y + ry);
            painter.line_segment([p_l, p_t], stroke);
            painter.line_segment([p_t, p_r], stroke);
            painter.line_segment([p_r, p_b], stroke);
            painter.line_segment([p_b, p_l], stroke);
            painter.circle_filled(c, side * 0.09, color);
        }
        Icon::Star => {
            let outer = side * 0.36;
            let inner = side * 0.16;
            let mut pts = Vec::with_capacity(10);
            for i in 0..10 {
                let ang = -std::f32::consts::FRAC_PI_2 + (i as f32) * (std::f32::consts::PI / 5.0);
                let rad = if i % 2 == 0 { outer } else { inner };
                pts.push(c + Vec2::new(ang.cos(), ang.sin()) * rad);
            }
            for i in 0..10 {
                painter.line_segment([pts[i], pts[(i + 1) % 10]], stroke);
            }
        }
        Icon::Folder => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.28),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.16),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(box_r.left(), box_r.top()),
                    Pos2::new(box_r.left() + side * 0.06, r.top() + side * 0.18),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(box_r.left() + side * 0.06, r.top() + side * 0.18),
                    Pos2::new(box_r.left() + side * 0.34, r.top() + side * 0.18),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(box_r.left() + side * 0.34, r.top() + side * 0.18),
                    Pos2::new(box_r.left() + side * 0.42, box_r.top()),
                ],
                stroke,
            );
        }
        Icon::FolderPlus => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.28),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.16),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(box_r.left() + side * 0.06, r.top() + side * 0.18),
                    Pos2::new(box_r.left() + side * 0.34, r.top() + side * 0.18),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(box_r.left() + side * 0.34, r.top() + side * 0.18),
                    Pos2::new(box_r.left() + side * 0.42, box_r.top()),
                ],
                stroke,
            );
            let plus = side * 0.13;
            let pc = Pos2::new(c.x, box_r.center().y + side * 0.02);
            painter.line_segment(
                [Pos2::new(pc.x - plus, pc.y), Pos2::new(pc.x + plus, pc.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(pc.x, pc.y - plus), Pos2::new(pc.x, pc.y + plus)],
                stroke,
            );
        }
        Icon::SortAsc | Icon::SortDesc => {
            let sx = c.x - side * 0.16;
            let top_y = r.top() + side * 0.20;
            let bot_y = r.bottom() - side * 0.20;
            painter.line_segment([Pos2::new(sx, top_y), Pos2::new(sx, bot_y)], stroke);
            let aw = side * 0.13;
            if icon == Icon::SortAsc {
                painter.line_segment(
                    [Pos2::new(sx, top_y), Pos2::new(sx - aw, top_y + aw)],
                    stroke,
                );
                painter.line_segment(
                    [Pos2::new(sx, top_y), Pos2::new(sx + aw, top_y + aw)],
                    stroke,
                );
            } else {
                painter.line_segment(
                    [Pos2::new(sx, bot_y), Pos2::new(sx - aw, bot_y - aw)],
                    stroke,
                );
                painter.line_segment(
                    [Pos2::new(sx, bot_y), Pos2::new(sx + aw, bot_y - aw)],
                    stroke,
                );
            }
            for (idx, w_frac) in [0.18_f32, 0.28, 0.38].iter().enumerate() {
                let y = top_y + (idx as f32) * (bot_y - top_y) * 0.45;
                let x0 = c.x + side * 0.04;
                painter.line_segment(
                    [Pos2::new(x0, y), Pos2::new(x0 + side * *w_frac, y)],
                    stroke,
                );
            }
        }
        Icon::Rename => {
            let p1 = Pos2::new(r.left() + side * 0.20, r.bottom() - side * 0.20);
            let p2 = Pos2::new(r.right() - side * 0.22, r.top() + side * 0.22);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, r.bottom() - side * 0.14),
                    Pos2::new(r.right() - side * 0.16, r.bottom() - side * 0.14),
                ],
                stroke,
            );
        }
        Icon::Paste => {
            let board = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.20, r.top() + side * 0.22),
                Pos2::new(r.right() - side * 0.20, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(board, 1.5, stroke, egui::StrokeKind::Middle);
            let clip = Rect::from_center_size(
                Pos2::new(c.x, r.top() + side * 0.20),
                Vec2::new(side * 0.26, side * 0.12),
            );
            painter.rect_stroke(clip, 1.5, stroke, egui::StrokeKind::Middle);
        }
        Icon::Duplicate => {
            let back = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.14),
                Pos2::new(r.right() - side * 0.30, r.bottom() - side * 0.30),
            );
            let front = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.30, r.top() + side * 0.30),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment([back.left_bottom(), back.left_top()], stroke);
            painter.line_segment([back.left_top(), back.right_top()], stroke);
            let p_c = front.center();
            let d = side * 0.11;
            painter.line_segment(
                [Pos2::new(p_c.x - d, p_c.y), Pos2::new(p_c.x + d, p_c.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(p_c.x, p_c.y - d), Pos2::new(p_c.x, p_c.y + d)],
                stroke,
            );
        }
        Icon::Viewer => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.18),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.18),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
            let tri = [
                Pos2::new(c.x - side * 0.08, c.y - side * 0.12),
                Pos2::new(c.x + side * 0.14, c.y),
                Pos2::new(c.x - side * 0.08, c.y + side * 0.12),
            ];
            painter.line_segment([tri[0], tri[1]], stroke);
            painter.line_segment([tri[1], tri[2]], stroke);
            painter.line_segment([tri[2], tri[0]], stroke);
        }
        Icon::ArrowLeft => {
            let left_x = r.left() + side * 0.20;
            let right_x = r.right() - side * 0.20;
            let aw = side * 0.22;
            painter.line_segment([Pos2::new(left_x, c.y), Pos2::new(right_x, c.y)], stroke);
            painter.line_segment(
                [Pos2::new(left_x, c.y), Pos2::new(left_x + aw, c.y - aw)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(left_x, c.y), Pos2::new(left_x + aw, c.y + aw)],
                stroke,
            );
        }
        Icon::ArrowUp | Icon::ArrowDown | Icon::ArrowToTop | Icon::ArrowToBottom => {
            let top_y = r.top() + side * 0.20;
            let bot_y = r.bottom() - side * 0.20;
            let aw = side * 0.18;
            match icon {
                Icon::ArrowUp => {
                    painter.line_segment([Pos2::new(c.x, top_y), Pos2::new(c.x, bot_y)], stroke);
                    painter.line_segment(
                        [Pos2::new(c.x, top_y), Pos2::new(c.x - aw, top_y + aw)],
                        stroke,
                    );
                    painter.line_segment(
                        [Pos2::new(c.x, top_y), Pos2::new(c.x + aw, top_y + aw)],
                        stroke,
                    );
                }
                Icon::ArrowDown => {
                    painter.line_segment([Pos2::new(c.x, top_y), Pos2::new(c.x, bot_y)], stroke);
                    painter.line_segment(
                        [Pos2::new(c.x, bot_y), Pos2::new(c.x - aw, bot_y - aw)],
                        stroke,
                    );
                    painter.line_segment(
                        [Pos2::new(c.x, bot_y), Pos2::new(c.x + aw, bot_y - aw)],
                        stroke,
                    );
                }
                Icon::ArrowToTop => {
                    let bar_l = r.left() + side * 0.22;
                    let bar_r = r.right() - side * 0.22;
                    let shaft_top = top_y + side * 0.14;
                    painter
                        .line_segment([Pos2::new(bar_l, top_y), Pos2::new(bar_r, top_y)], stroke);
                    painter
                        .line_segment([Pos2::new(c.x, shaft_top), Pos2::new(c.x, bot_y)], stroke);
                    painter.line_segment(
                        [
                            Pos2::new(c.x, shaft_top),
                            Pos2::new(c.x - aw, shaft_top + aw),
                        ],
                        stroke,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(c.x, shaft_top),
                            Pos2::new(c.x + aw, shaft_top + aw),
                        ],
                        stroke,
                    );
                }
                _ => {
                    let bar_l = r.left() + side * 0.22;
                    let bar_r = r.right() - side * 0.22;
                    let shaft_bot = bot_y - side * 0.14;
                    painter
                        .line_segment([Pos2::new(bar_l, bot_y), Pos2::new(bar_r, bot_y)], stroke);
                    painter
                        .line_segment([Pos2::new(c.x, top_y), Pos2::new(c.x, shaft_bot)], stroke);
                    painter.line_segment(
                        [
                            Pos2::new(c.x, shaft_bot),
                            Pos2::new(c.x - aw, shaft_bot - aw),
                        ],
                        stroke,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(c.x, shaft_bot),
                            Pos2::new(c.x + aw, shaft_bot - aw),
                        ],
                        stroke,
                    );
                }
            }
        }
        Icon::Check => {
            let p1 = Pos2::new(r.left() + side * 0.20, c.y + side * 0.02);
            let p2 = Pos2::new(c.x - side * 0.04, r.bottom() - side * 0.24);
            let p3 = Pos2::new(r.right() - side * 0.18, r.top() + side * 0.24);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
        }
        Icon::Close => {
            let d = side * 0.24;
            painter.line_segment(
                [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
                stroke,
            );
        }
        Icon::FloatPanel => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.24),
                Pos2::new(r.right() - side * 0.24, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            let p_tr = Pos2::new(r.right() - side * 0.14, r.top() + side * 0.14);
            painter.line_segment([c, p_tr], stroke);
            painter.line_segment([p_tr, Pos2::new(p_tr.x - side * 0.22, p_tr.y)], stroke);
            painter.line_segment([p_tr, Pos2::new(p_tr.x, p_tr.y + side * 0.22)], stroke);
        }
        Icon::DockPanel => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.16),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            let div_x = box_r.right() - box_r.width() * 0.34;
            painter.line_segment(
                [
                    Pos2::new(div_x, box_r.top()),
                    Pos2::new(div_x, box_r.bottom()),
                ],
                stroke,
            );
        }
        Icon::Separator => {
            painter.line_segment(
                [
                    Pos2::new(c.x, r.top() + side * 0.16),
                    Pos2::new(c.x, r.bottom() - side * 0.16),
                ],
                stroke,
            );
        }
        Icon::NewFile => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.20, r.top() + side * 0.14),
                Pos2::new(r.right() - side * 0.20, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            let arm = side * 0.16;
            painter.line_segment(
                [Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - arm), Pos2::new(c.x, c.y + arm)],
                stroke,
            );
        }
        Icon::Save => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.16, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.16, r.bottom() - side * 0.16),
            );
            painter.rect_stroke(box_r, 1.5, stroke, egui::StrokeKind::Middle);
            let top_slot = Rect::from_min_max(
                Pos2::new(box_r.left() + side * 0.14, box_r.top()),
                Pos2::new(box_r.right() - side * 0.18, box_r.top() + side * 0.22),
            );
            painter.rect_stroke(top_slot, 0.5, stroke, egui::StrokeKind::Middle);
            let bot_slot = Rect::from_min_max(
                Pos2::new(box_r.left() + side * 0.14, box_r.bottom() - side * 0.26),
                Pos2::new(box_r.right() - side * 0.14, box_r.bottom()),
            );
            painter.rect_stroke(bot_slot, 0.5, stroke, egui::StrokeKind::Middle);
        }
        Icon::Export => {
            let y_bot = r.bottom() - side * 0.18;
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, y_bot - side * 0.16),
                    Pos2::new(r.left() + side * 0.18, y_bot),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, y_bot),
                    Pos2::new(r.right() - side * 0.18, y_bot),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.right() - side * 0.18, y_bot),
                    Pos2::new(r.right() - side * 0.18, y_bot - side * 0.16),
                ],
                stroke,
            );
            let tip = Pos2::new(c.x, r.top() + side * 0.16);
            painter.line_segment([Pos2::new(c.x, c.y + side * 0.16), tip], stroke);
            let aw = side * 0.16;
            painter.line_segment([tip, Pos2::new(tip.x - aw, tip.y + aw)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x + aw, tip.y + aw)], stroke);
        }
        Icon::Undo | Icon::Redo => {
            let is_undo = icon == Icon::Undo;
            let dir = if is_undo { -1.0 } else { 1.0 };
            let tip = Pos2::new(c.x + dir * side * 0.30, c.y - side * 0.08);
            let tail = Pos2::new(c.x - dir * side * 0.28, c.y + side * 0.24);
            let mid = Pos2::new(c.x - dir * side * 0.10, c.y - side * 0.14);
            painter.line_segment([tip, mid], stroke);
            painter.line_segment([mid, Pos2::new(tail.x, c.y - side * 0.04)], stroke);
            painter.line_segment([Pos2::new(tail.x, c.y - side * 0.04), tail], stroke);
            let aw = side * 0.14;
            painter.line_segment([tip, Pos2::new(tip.x - dir * aw, tip.y - aw * 0.5)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x - dir * aw * 0.2, tip.y + aw)], stroke);
        }
        Icon::Layers => {
            let dy = side * 0.16;
            let dx = side * 0.34;
            let top = vec![
                Pos2::new(c.x, c.y - dy * 2.0),
                Pos2::new(c.x + dx, c.y - dy * 0.8),
                Pos2::new(c.x, c.y + dy * 0.4),
                Pos2::new(c.x - dx, c.y - dy * 0.8),
            ];
            painter.add(egui::Shape::closed_line(top, stroke));
            for offset in [dy * 1.1, dy * 2.0] {
                painter.line_segment(
                    [
                        Pos2::new(c.x - dx, c.y - dy * 0.8 + offset),
                        Pos2::new(c.x, c.y + dy * 0.4 + offset),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        Pos2::new(c.x, c.y + dy * 0.4 + offset),
                        Pos2::new(c.x + dx, c.y - dy * 0.8 + offset),
                    ],
                    stroke,
                );
            }
        }
        Icon::History => {
            let rad = side * 0.30;
            painter.circle_stroke(c, rad, stroke);
            painter.line_segment([c, Pos2::new(c.x, c.y - rad * 0.62)], stroke);
            painter.line_segment([c, Pos2::new(c.x + rad * 0.52, c.y + rad * 0.25)], stroke);
        }
        Icon::Move => {
            let arm = side * 0.34;
            let aw = side * 0.11;
            painter.line_segment(
                [Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - arm), Pos2::new(c.x, c.y + arm)],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - arm, c.y),
                    Pos2::new(c.x - arm + aw, c.y - aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - arm, c.y),
                    Pos2::new(c.x - arm + aw, c.y + aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + arm, c.y),
                    Pos2::new(c.x + arm - aw, c.y - aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + arm, c.y),
                    Pos2::new(c.x + arm - aw, c.y + aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - arm),
                    Pos2::new(c.x - aw, c.y - arm + aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - arm),
                    Pos2::new(c.x + aw, c.y - arm + aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y + arm),
                    Pos2::new(c.x - aw, c.y + arm - aw),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y + arm),
                    Pos2::new(c.x + aw, c.y + arm - aw),
                ],
                stroke,
            );
        }
        Icon::Hand => {
            let palm = Rect::from_min_max(
                Pos2::new(c.x - side * 0.20, c.y - side * 0.04),
                Pos2::new(c.x + side * 0.22, c.y + side * 0.32),
            );
            painter.rect_stroke(palm, 3.0, stroke, egui::StrokeKind::Middle);
            for dx in [-0.14, -0.04, 0.06, 0.16] {
                painter.line_segment(
                    [
                        Pos2::new(c.x + side * dx, palm.top()),
                        Pos2::new(c.x + side * dx, c.y - side * 0.30),
                    ],
                    stroke,
                );
            }
        }
        Icon::Brush => {
            painter.line_segment(
                [
                    Pos2::new(r.right() - side * 0.16, r.top() + side * 0.16),
                    Pos2::new(c.x - side * 0.02, c.y + side * 0.04),
                ],
                stroke,
            );
            painter.circle_stroke(
                Pos2::new(c.x - side * 0.16, c.y + side * 0.18),
                side * 0.14,
                stroke,
            );
        }
        Icon::Eraser => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.16, r.top() + side * 0.28),
                Pos2::new(r.right() - side * 0.16, r.bottom() - side * 0.22),
            );
            painter.rect_stroke(box_r, 2.0, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [Pos2::new(c.x, box_r.top()), Pos2::new(c.x, box_r.bottom())],
                stroke,
            );
        }
        Icon::SelectRect => {
            let b = r.shrink(side * 0.18);
            let seg = side * 0.16;
            painter.line_segment([b.left_top(), Pos2::new(b.left() + seg, b.top())], stroke);
            painter.line_segment([b.left_top(), Pos2::new(b.left(), b.top() + seg)], stroke);
            painter.line_segment([b.right_top(), Pos2::new(b.right() - seg, b.top())], stroke);
            painter.line_segment([b.right_top(), Pos2::new(b.right(), b.top() + seg)], stroke);
            painter.line_segment(
                [b.left_bottom(), Pos2::new(b.left() + seg, b.bottom())],
                stroke,
            );
            painter.line_segment(
                [b.left_bottom(), Pos2::new(b.left(), b.bottom() - seg)],
                stroke,
            );
            painter.line_segment(
                [b.right_bottom(), Pos2::new(b.right() - seg, b.bottom())],
                stroke,
            );
            painter.line_segment(
                [b.right_bottom(), Pos2::new(b.right(), b.bottom() - seg)],
                stroke,
            );
        }
        Icon::Crop => {
            let m = side * 0.24;
            painter.line_segment(
                [
                    Pos2::new(r.left() + m, r.top() + side * 0.12),
                    Pos2::new(r.left() + m, r.bottom() - m),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + m, r.bottom() - m),
                    Pos2::new(r.right() - side * 0.12, r.bottom() - m),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.12, r.top() + m),
                    Pos2::new(r.right() - m, r.top() + m),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.right() - m, r.top() + m),
                    Pos2::new(r.right() - m, r.bottom() - side * 0.12),
                ],
                stroke,
            );
        }
        Icon::Eyedropper => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, r.bottom() - side * 0.18),
                    Pos2::new(r.right() - side * 0.24, r.top() + side * 0.24),
                ],
                stroke,
            );
            painter.circle_stroke(
                Pos2::new(r.right() - side * 0.22, r.top() + side * 0.22),
                side * 0.11,
                stroke,
            );
        }
        Icon::Text => {
            let ty = r.top() + side * 0.20;
            let by = r.bottom() - side * 0.18;
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.20, ty),
                    Pos2::new(r.right() - side * 0.20, ty),
                ],
                stroke,
            );
            painter.line_segment([Pos2::new(c.x, ty), Pos2::new(c.x, by)], stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x - side * 0.14, by),
                    Pos2::new(c.x + side * 0.14, by),
                ],
                stroke,
            );
        }
        Icon::Shape => {
            let sq = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.14),
                Pos2::new(c.x + side * 0.04, c.y + side * 0.04),
            );
            painter.rect_stroke(sq, 1.0, stroke, egui::StrokeKind::Middle);
            painter.circle_stroke(
                Pos2::new(c.x + side * 0.14, c.y + side * 0.14),
                side * 0.20,
                stroke,
            );
        }
        Icon::ShapeRect => {
            let b = r.shrink(side * 0.17);
            painter.rect_stroke(b, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
        }
        Icon::ShapeEllipse => {
            painter.circle_stroke(c, side * 0.35, stroke);
        }
        Icon::ShapePolygon => {
            let pts = [
                Pos2::new(c.x, r.top() + side * 0.14),
                Pos2::new(r.right() - side * 0.16, c.y - side * 0.10),
                Pos2::new(r.right() - side * 0.16, c.y + side * 0.20),
                Pos2::new(c.x, r.bottom() - side * 0.14),
                Pos2::new(r.left() + side * 0.16, c.y + side * 0.20),
                Pos2::new(r.left() + side * 0.16, c.y - side * 0.10),
            ];
            let mut closed = pts.to_vec();
            closed.push(pts[0]);
            painter.add(egui::Shape::line(closed, stroke));
        }
        Icon::ShapeStar => {
            let mut pts = Vec::with_capacity(11);
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / 10.0;
                let rad = if i % 2 == 0 { side * 0.36 } else { side * 0.16 };
                pts.push(Pos2::new(c.x + a.cos() * rad, c.y + a.sin() * rad));
            }
            pts.push(pts[0]);
            painter.add(egui::Shape::line(pts, stroke));
        }
        Icon::ShapeLine => {
            let a = Pos2::new(r.left() + side * 0.18, r.bottom() - side * 0.18);
            let b = Pos2::new(r.right() - side * 0.18, r.top() + side * 0.18);
            painter.line_segment([a, b], stroke);
            painter.circle_filled(a, side * 0.07, color);
            painter.circle_filled(b, side * 0.07, color);
        }
        Icon::PaintBucket => {
            let b = r.shrink(side * 0.2);
            painter.rect_stroke(b, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(b.left(), b.center().y),
                    Pos2::new(b.right(), b.center().y),
                ],
                stroke,
            );
            painter.circle_filled(
                Pos2::new(b.right() + side * 0.08, b.bottom() - side * 0.08),
                side * 0.1,
                color,
            );
        }
        Icon::Gradient => {
            let b = r.shrink(side * 0.16);
            painter.rect_stroke(b, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(b.left() + b.width() * 0.33, b.top()),
                    Pos2::new(b.left() + b.width() * 0.33, b.bottom()),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(b.left() + b.width() * 0.66, b.top()),
                    Pos2::new(b.left() + b.width() * 0.66, b.bottom()),
                ],
                stroke,
            );
        }
        Icon::Liquify => {
            let c = r.center();
            painter.circle_stroke(Pos2::new(c.x, c.y + side * 0.1), side * 0.28, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x, r.top() + side * 0.14),
                    Pos2::new(c.x - side * 0.24, c.y + side * 0.04),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, r.top() + side * 0.14),
                    Pos2::new(c.x + side * 0.24, c.y + side * 0.04),
                ],
                stroke,
            );
        }
        Icon::EyeOff => {
            painter.circle_stroke(c, side * 0.14, stroke);
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.16, r.top() + side * 0.16),
                    Pos2::new(r.right() - side * 0.16, r.bottom() - side * 0.16),
                ],
                stroke,
            );
        }
        Icon::Lock | Icon::Unlock => {
            let body = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.20, c.y - side * 0.02),
                Pos2::new(r.right() - side * 0.20, r.bottom() - side * 0.14),
            );
            painter.rect_stroke(body, 1.5, stroke, egui::StrokeKind::Middle);
            let sh_l = c.x - side * 0.16;
            let sh_r = c.x + side * 0.16;
            let sh_t = r.top() + side * 0.18;
            painter.line_segment([Pos2::new(sh_l, body.top()), Pos2::new(sh_l, sh_t)], stroke);
            painter.line_segment([Pos2::new(sh_l, sh_t), Pos2::new(sh_r, sh_t)], stroke);
            if icon == Icon::Lock {
                painter.line_segment([Pos2::new(sh_r, sh_t), Pos2::new(sh_r, body.top())], stroke);
            }
        }
        Icon::Plus => {
            let arm = side * 0.28;
            painter.line_segment(
                [Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - arm), Pos2::new(c.x, c.y + arm)],
                stroke,
            );
        }
        Icon::Mask => {
            let b = r.shrink(side * 0.16);
            painter.rect_stroke(b, 1.5, stroke, egui::StrokeKind::Middle);
            painter.circle_stroke(c, side * 0.18, stroke);
        }
        Icon::Grid => {
            let b = r.shrink(side * 0.16);
            painter.rect_stroke(b, 1.5, stroke, egui::StrokeKind::Middle);
            let x1 = b.left() + b.width() / 3.0;
            let x2 = b.left() + b.width() * 2.0 / 3.0;
            let y1 = b.top() + b.height() / 3.0;
            let y2 = b.top() + b.height() * 2.0 / 3.0;
            painter.line_segment([Pos2::new(x1, b.top()), Pos2::new(x1, b.bottom())], stroke);
            painter.line_segment([Pos2::new(x2, b.top()), Pos2::new(x2, b.bottom())], stroke);
            painter.line_segment([Pos2::new(b.left(), y1), Pos2::new(b.right(), y1)], stroke);
            painter.line_segment([Pos2::new(b.left(), y2), Pos2::new(b.right(), y2)], stroke);
        }
        Icon::Ruler => {
            let b = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, c.y - side * 0.22),
                Pos2::new(r.right() - side * 0.14, c.y + side * 0.22),
            );
            painter.rect_stroke(b, 1.5, stroke, egui::StrokeKind::Middle);
            for frac in [0.25, 0.50, 0.75] {
                let x = b.left() + b.width() * frac;
                painter.line_segment(
                    [
                        Pos2::new(x, b.top()),
                        Pos2::new(x, b.top() + b.height() * 0.45),
                    ],
                    stroke,
                );
            }
        }
        Icon::Guides => {
            let gx = r.left() + side * 0.34;
            let gy = r.top() + side * 0.34;
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.14, gy),
                    Pos2::new(r.right() - side * 0.14, gy),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(gx, r.top() + side * 0.14),
                    Pos2::new(gx, r.bottom() - side * 0.14),
                ],
                stroke,
            );
            painter.circle_filled(Pos2::new(gx, gy), side * 0.08, color);
        }
        Icon::SwapColors => {
            let y1 = c.y - side * 0.16;
            let y2 = c.y + side * 0.16;
            let lx = r.left() + side * 0.20;
            let rx = r.right() - side * 0.20;
            let aw = side * 0.11;
            painter.line_segment([Pos2::new(lx, y1), Pos2::new(rx, y1)], stroke);
            painter.line_segment([Pos2::new(rx, y1), Pos2::new(rx - aw, y1 - aw)], stroke);
            painter.line_segment([Pos2::new(rx, y1), Pos2::new(rx - aw, y1 + aw)], stroke);
            painter.line_segment([Pos2::new(rx, y2), Pos2::new(lx, y2)], stroke);
            painter.line_segment([Pos2::new(lx, y2), Pos2::new(lx + aw, y2 - aw)], stroke);
            painter.line_segment([Pos2::new(lx, y2), Pos2::new(lx + aw, y2 + aw)], stroke);
        }
        Icon::Edit => {
            let box_r = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.14, r.top() + side * 0.22),
                Pos2::new(r.right() - side * 0.22, r.bottom() - side * 0.14),
            );
            painter.line_segment([box_r.right_top(), box_r.left_top()], stroke);
            painter.line_segment([box_r.left_top(), box_r.left_bottom()], stroke);
            painter.line_segment([box_r.left_bottom(), box_r.right_bottom()], stroke);
            painter.line_segment([box_r.right_bottom(), box_r.right_center()], stroke);
            let tip = Pos2::new(c.x - side * 0.04, c.y + side * 0.04);
            let tail = Pos2::new(r.right() - side * 0.14, r.top() + side * 0.14);
            painter.line_segment(
                [tip, tail],
                Stroke::new((stroke.width * 1.4).max(1.8), color),
            );
        }
        Icon::Print => {
            let body = Rect::from_min_max(
                Pos2::new(r.left() + side * 0.10, c.y - side * 0.14),
                Pos2::new(r.right() - side * 0.10, c.y + side * 0.12),
            );
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Middle);
            let top = Rect::from_min_max(
                Pos2::new(c.x - side * 0.22, r.top() + side * 0.10),
                Pos2::new(c.x + side * 0.22, body.top()),
            );
            painter.line_segment([top.left_bottom(), top.left_top()], stroke);
            painter.line_segment([top.left_top(), top.right_top()], stroke);
            painter.line_segment([top.right_top(), top.right_bottom()], stroke);
            let sheet = Rect::from_min_max(
                Pos2::new(c.x - side * 0.22, body.bottom()),
                Pos2::new(c.x + side * 0.22, r.bottom() - side * 0.10),
            );
            painter.rect_stroke(sheet, 1.5, stroke, egui::StrokeKind::Middle);
        }
        Icon::Resize => {
            let lo = Pos2::new(r.left() + side * 0.18, r.bottom() - side * 0.18);
            let hi = Pos2::new(r.right() - side * 0.18, r.top() + side * 0.18);
            painter.line_segment([lo, hi], stroke);
            let aw = side * 0.10;
            painter.line_segment([hi, Pos2::new(hi.x - aw, hi.y + aw * 0.2)], stroke);
            painter.line_segment([hi, Pos2::new(hi.x - aw * 0.2, hi.y + aw)], stroke);
            painter.line_segment([lo, Pos2::new(lo.x + aw, lo.y - aw * 0.2)], stroke);
            painter.line_segment([lo, Pos2::new(lo.x + aw * 0.2, lo.y - aw)], stroke);
        }
        Icon::Magnet => {
            let lx = r.left() + side * 0.28;
            let rx = r.right() - side * 0.28;
            let top = r.top() + side * 0.20;
            let bot = r.bottom() - side * 0.22;
            painter.line_segment([Pos2::new(lx, top), Pos2::new(lx, bot)], stroke);
            painter.line_segment([Pos2::new(rx, top), Pos2::new(rx, bot)], stroke);
            painter.line_segment([Pos2::new(lx, bot), Pos2::new(rx, bot)], stroke);
        }
        Icon::SelectEllipse => {
            painter.circle_stroke(c, side * 0.36, stroke);
        }
        Icon::Lasso | Icon::PolyLasso | Icon::MagneticLasso => {
            painter.circle_stroke(Pos2::new(c.x, c.y - side * 0.08), side * 0.30, stroke);
            painter.circle_filled(
                Pos2::new(c.x - side * 0.22, c.y + side * 0.26),
                side * 0.08,
                color,
            );
        }
        Icon::MagicWand | Icon::Sparkles => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.16, r.bottom() - side * 0.16),
                    Pos2::new(r.right() - side * 0.26, r.top() + side * 0.26),
                ],
                stroke,
            );
            painter.circle_filled(
                Pos2::new(r.right() - side * 0.20, r.top() + side * 0.20),
                side * 0.09,
                color,
            );
        }
        Icon::PenTool => {
            let pts = vec![
                Pos2::new(r.left() + side * 0.16, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.22, c.y - side * 0.06),
                Pos2::new(c.x - side * 0.06, r.bottom() - side * 0.22),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.circle_filled(c, side * 0.08, color);
        }
        Icon::DirectSelect => {
            let pts = vec![
                Pos2::new(r.left() + side * 0.22, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.18, c.y + side * 0.02),
                Pos2::new(c.x - side * 0.02, r.bottom() - side * 0.16),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::ObjectSelect => {
            let pts = vec![
                Pos2::new(r.left() + side * 0.22, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.18, c.y + side * 0.02),
                Pos2::new(c.x - side * 0.02, r.bottom() - side * 0.16),
            ];
            painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.0, color)));
        }
        Icon::FreeTransform => {
            painter.rect_stroke(r.shrink(side * 0.22), 1.0, stroke, egui::StrokeKind::Middle);
            for pt in [
                r.shrink(side * 0.18).left_top(),
                r.shrink(side * 0.18).right_top(),
                r.shrink(side * 0.18).left_bottom(),
                r.shrink(side * 0.18).right_bottom(),
            ] {
                painter.rect_filled(
                    Rect::from_center_size(pt, Vec2::splat(side * 0.16)),
                    0.5,
                    color,
                );
            }
        }
        Icon::SunContrast | Icon::Exposure => {
            painter.circle_stroke(c, side * 0.36, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x, r.top() + side * 0.14),
                    Pos2::new(c.x, r.bottom() - side * 0.14),
                ],
                stroke,
            );
        }
        Icon::Curves => {
            painter.rect_stroke(r.shrink(side * 0.14), 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, r.bottom() - side * 0.18),
                    Pos2::new(r.right() - side * 0.18, r.top() + side * 0.18),
                ],
                stroke,
            );
        }
        Icon::Histogram => {
            let bot = r.bottom() - side * 0.16;
            for (i, h) in [(0.24, 0.25), (0.42, 0.55), (0.60, 0.68), (0.78, 0.38)] {
                let x = r.left() + side * i;
                painter.line_segment([Pos2::new(x, bot), Pos2::new(x, bot - side * h)], stroke);
            }
        }
        Icon::Blur => {
            painter.circle_stroke(Pos2::new(c.x, c.y + side * 0.08), side * 0.28, stroke);
        }
        Icon::Sharpen => {
            let pts = vec![
                Pos2::new(c.x, r.top() + side * 0.16),
                Pos2::new(r.right() - side * 0.16, r.bottom() - side * 0.16),
                Pos2::new(r.left() + side * 0.16, r.bottom() - side * 0.16),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Noise | Icon::Mosaic => {
            for (dx, dy) in [
                (-0.22, -0.22),
                (0.20, -0.18),
                (0.0, 0.02),
                (-0.18, 0.22),
                (0.22, 0.20),
            ] {
                painter.circle_filled(
                    Pos2::new(c.x + side * dx, c.y + side * dy),
                    side * 0.07,
                    color,
                );
            }
        }
        Icon::AlignLeft | Icon::AlignCenterH | Icon::AlignRight => {
            let x = match icon {
                Icon::AlignLeft => r.left() + side * 0.18,
                Icon::AlignRight => r.right() - side * 0.18,
                _ => c.x,
            };
            painter.line_segment(
                [
                    Pos2::new(x, r.top() + side * 0.14),
                    Pos2::new(x, r.bottom() - side * 0.14),
                ],
                stroke,
            );
            painter.rect_stroke(
                Rect::from_center_size(
                    Pos2::new(c.x, c.y - side * 0.16),
                    Vec2::new(side * 0.44, side * 0.16),
                ),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_center_size(
                    Pos2::new(c.x, c.y + side * 0.16),
                    Vec2::new(side * 0.30, side * 0.16),
                ),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        Icon::AlignTop | Icon::AlignCenterV | Icon::AlignBottom => {
            let y = match icon {
                Icon::AlignTop => r.top() + side * 0.18,
                Icon::AlignBottom => r.bottom() - side * 0.18,
                _ => c.y,
            };
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.14, y),
                    Pos2::new(r.right() - side * 0.14, y),
                ],
                stroke,
            );
            painter.rect_stroke(
                Rect::from_center_size(
                    Pos2::new(c.x - side * 0.16, c.y),
                    Vec2::new(side * 0.16, side * 0.44),
                ),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_center_size(
                    Pos2::new(c.x + side * 0.16, c.y),
                    Vec2::new(side * 0.16, side * 0.30),
                ),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        Icon::DistributeH => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.18, r.top() + side * 0.14),
                    Pos2::new(r.left() + side * 0.18, r.bottom() - side * 0.14),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.right() - side * 0.18, r.top() + side * 0.14),
                    Pos2::new(r.right() - side * 0.18, r.bottom() - side * 0.14),
                ],
                stroke,
            );
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::new(side * 0.24, side * 0.48)),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        Icon::DistributeV => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.14, r.top() + side * 0.18),
                    Pos2::new(r.right() - side * 0.14, r.top() + side * 0.18),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + side * 0.14, r.bottom() - side * 0.18),
                    Pos2::new(r.right() - side * 0.14, r.bottom() - side * 0.18),
                ],
                stroke,
            );
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::new(side * 0.48, side * 0.24)),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Ui;

    #[test]
    fn svg_icons_parse_and_render_when_enabled() {
        let ctx = Context::default();
        set_use_svg_icons(&ctx, true);
        assert!(use_svg_icons(&ctx));
        let all = [
            Icon::ImageFile,
            Icon::OpenFile,
            Icon::FolderOpen,
            Icon::Refresh,
            Icon::ChevronLeft,
            Icon::ChevronRight,
            Icon::ChevronUp,
            Icon::ChevronDown,
            Icon::ZoomIn,
            Icon::ZoomOut,
            Icon::ActualSize,
            Icon::FitView,
            Icon::Fullscreen,
            Icon::FullscreenExit,
            Icon::RotateLeft,
            Icon::RotateRight,
            Icon::ResetRotate,
            Icon::FlipHorizontal,
            Icon::FlipVertical,
            Icon::ColorTune,
            Icon::MoreHorizontal,
            Icon::Copy,
            Icon::CopyPath,
            Icon::ExternalOpen,
            Icon::CopyTo,
            Icon::MoveTo,
            Icon::Trash,
            Icon::DeleteForever,
            Icon::Filmstrip,
            Icon::ViewSingle,
            Icon::ViewDual,
            Icon::ViewManhwa,
            Icon::Sliders,
            Icon::Settings,
            Icon::Info,
            Icon::Pin,
            Icon::PinOff,
            Icon::FloatPanel,
            Icon::DockPanel,
            Icon::Separator,
            Icon::ViewGrid,
            Icon::ViewList,
            Icon::ViewTable,
            Icon::Search,
            Icon::Eye,
            Icon::Star,
            Icon::Folder,
            Icon::FolderPlus,
            Icon::SortAsc,
            Icon::SortDesc,
            Icon::Rename,
            Icon::Paste,
            Icon::Duplicate,
            Icon::Viewer,
            Icon::ArrowLeft,
            Icon::ArrowUp,
            Icon::ArrowDown,
            Icon::ArrowToTop,
            Icon::ArrowToBottom,
            Icon::Check,
            Icon::Close,
            Icon::NewFile,
            Icon::Save,
            Icon::Export,
            Icon::Undo,
            Icon::Redo,
            Icon::Layers,
            Icon::History,
            Icon::Move,
            Icon::Hand,
            Icon::Brush,
            Icon::Eraser,
            Icon::SelectRect,
            Icon::Crop,
            Icon::Eyedropper,
            Icon::Text,
            Icon::Shape,
            Icon::ShapeRect,
            Icon::ShapeEllipse,
            Icon::ShapePolygon,
            Icon::ShapeStar,
            Icon::ShapeLine,
            Icon::Gradient,
            Icon::EyeOff,
            Icon::Lock,
            Icon::Unlock,
            Icon::Plus,
            Icon::Mask,
            Icon::Grid,
            Icon::Ruler,
            Icon::Guides,
            Icon::SwapColors,
            Icon::Edit,
            Icon::Print,
            Icon::Resize,
            Icon::Magnet,
            Icon::SelectEllipse,
            Icon::Lasso,
            Icon::PolyLasso,
            Icon::MagneticLasso,
            Icon::MagicWand,
            Icon::PenTool,
            Icon::DirectSelect,
            Icon::ObjectSelect,
            Icon::FreeTransform,
            Icon::SunContrast,
            Icon::Exposure,
            Icon::Curves,
            Icon::Histogram,
            Icon::Sparkles,
            Icon::Blur,
            Icon::Sharpen,
            Icon::Noise,
            Icon::Mosaic,
            Icon::AlignLeft,
            Icon::AlignCenterH,
            Icon::AlignRight,
            Icon::AlignTop,
            Icon::AlignCenterV,
            Icon::AlignBottom,
            Icon::DistributeH,
            Icon::DistributeV,
        ];
        let opts = usvg::Options::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui: &mut Ui| {
            for &ic in &all {
                assert!(ic.svg_source().starts_with("<svg "));
                assert!(
                    usvg::Tree::from_str(ic.svg_source(), &opts).is_ok(),
                    "SVG failed to parse for {ic:?}"
                );
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
                paint_icon(ui.painter(), rect, ic, Color32::WHITE);
            }
        });
        out.textures_delta.clear();
    }

    #[test]
    fn from_token_maps_declarative_icon_names() {
        let cases = [
            ("info", Icon::Info),
            ("search", Icon::Search),
            ("sliders", Icon::Sliders),
            ("settings", Icon::Settings),
            ("color_tune", Icon::ColorTune),
            ("sparkles", Icon::ColorTune),
            ("edit", Icon::Edit),
            ("layers", Icon::Layers),
            ("star", Icon::Star),
            ("select_rect", Icon::SelectRect),
            ("crop", Icon::Crop),
            ("brush", Icon::Brush),
            ("eraser", Icon::Eraser),
            ("text", Icon::Text),
            ("shape", Icon::Shape),
            ("gradient", Icon::Gradient),
            ("export", Icon::Export),
            ("external_open", Icon::ExternalOpen),
            ("eye", Icon::Eye),
            ("refresh", Icon::Refresh),
            ("copy", Icon::Copy),
            ("folder", Icon::Folder),
            ("image", Icon::ImageFile),
        ];
        for (token, expected) in cases {
            assert_eq!(Icon::from_token(token), Some(expected), "token={token}");
        }
        assert_eq!(Icon::from_token("  SPARKLES "), Some(Icon::ColorTune));
        assert_eq!(Icon::from_token("unknown_icon_token"), None);
    }
}
