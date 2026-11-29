//! App-local Viewer top toolbar with progressive 1-by-1 smart overflow collapsing,
//! customizable ungrouped action order, per-item keep-visible priority, optional left Open
//! button, and inline `...` overflow menu.

use comp_egui_kit::{
    Icon, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, active_palette, popup_menu_with_options,
    toolbar_icon_button, toolbar_separator_sized,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{Align, Frame, Id, Layout, Margin, Order, Pos2, Rect, Stroke, Ui, UiBuilder};
use viewer_protocol::{
    QuickToolbarAlign, ViewerCommand, ViewerQuickActionConfig, ViewerQuickActionId, ViewerState,
    ViewerViewMode,
};

use super::ViewerUiIntent;
use crate::ui_prefs::ViewerUiPrefs;

pub const TOOLBAR_BTN_SIZE: f32 = 24.0;
const TOOLBAR_GAP: f32 = 2.0;
const TOOLBAR_SEP_W: f32 = 4.0;
const TOOLBAR_SEP_H: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Open,
    OpenFolder,
    Refresh,
    ZoomIn,
    ZoomOut,
    ActualSize,
    FitWindow,
    FlipH,
    FlipV,
    Prev,
    Fullscreen,
    Next,
    RotateLeft,
    RotateRight,
    ResetRotate,
    ViewSingle,
    ViewDual,
    ViewManhwa,
    ReaderOptions,
    Filmstrip,
    ColorAdjust,
    Inspector,
    Edit,
    BackToManager,
    Settings,
}

// Progressive 1-by-1 demotion priority order (unpinned actions collapse first in this order,
// followed by prioritized (`pinned`) actions if extreme narrow widths require further hiding).
const DEMOTION_ORDER: [ToolbarAction; 24] = [
    ToolbarAction::ReaderOptions,
    ToolbarAction::Inspector,
    ToolbarAction::Refresh,
    ToolbarAction::FlipV,
    ToolbarAction::FlipH,
    ToolbarAction::ResetRotate,
    ToolbarAction::RotateLeft,
    ToolbarAction::RotateRight,
    ToolbarAction::ActualSize,
    ToolbarAction::ColorAdjust,
    ToolbarAction::ViewManhwa,
    ToolbarAction::ViewDual,
    ToolbarAction::ViewSingle,
    ToolbarAction::Filmstrip,
    ToolbarAction::OpenFolder,
    ToolbarAction::FitWindow,
    ToolbarAction::ZoomOut,
    ToolbarAction::ZoomIn,
    ToolbarAction::Edit,
    ToolbarAction::BackToManager,
    ToolbarAction::Fullscreen,
    ToolbarAction::Prev,
    ToolbarAction::Next,
    ToolbarAction::Open,
];

const LEFT_GROUP: [ToolbarAction; 1] = [ToolbarAction::Open];
const RIGHT_SETTINGS_GROUP: [ToolbarAction; 1] = [ToolbarAction::Settings];

const fn action_to_quick_id(act: ToolbarAction) -> Option<ViewerQuickActionId> {
    match act {
        ToolbarAction::Open => Some(ViewerQuickActionId::OpenFile),
        ToolbarAction::OpenFolder => Some(ViewerQuickActionId::OpenFolder),
        ToolbarAction::Refresh => Some(ViewerQuickActionId::Refresh),
        ToolbarAction::ZoomIn => Some(ViewerQuickActionId::ZoomIn),
        ToolbarAction::ZoomOut => Some(ViewerQuickActionId::ZoomOut),
        ToolbarAction::ActualSize => Some(ViewerQuickActionId::ActualSize),
        ToolbarAction::FitWindow => Some(ViewerQuickActionId::FitWindow),
        ToolbarAction::FlipH => Some(ViewerQuickActionId::FlipH),
        ToolbarAction::FlipV => Some(ViewerQuickActionId::FlipV),
        ToolbarAction::Prev => Some(ViewerQuickActionId::Prev),
        ToolbarAction::Fullscreen => Some(ViewerQuickActionId::Fullscreen),
        ToolbarAction::Next => Some(ViewerQuickActionId::Next),
        ToolbarAction::RotateLeft => Some(ViewerQuickActionId::RotateLeft),
        ToolbarAction::RotateRight => Some(ViewerQuickActionId::RotateRight),
        ToolbarAction::ResetRotate => Some(ViewerQuickActionId::ResetRotate),
        ToolbarAction::ViewSingle => Some(ViewerQuickActionId::ViewSingle),
        ToolbarAction::ViewDual => Some(ViewerQuickActionId::ViewDual),
        ToolbarAction::ViewManhwa => Some(ViewerQuickActionId::ViewManhwa),
        ToolbarAction::ReaderOptions => Some(ViewerQuickActionId::ReaderOptions),
        ToolbarAction::Filmstrip => Some(ViewerQuickActionId::Filmstrip),
        ToolbarAction::ColorAdjust => Some(ViewerQuickActionId::ColorAdjust),
        ToolbarAction::Inspector => Some(ViewerQuickActionId::Inspector),
        ToolbarAction::Edit => Some(ViewerQuickActionId::Edit),
        ToolbarAction::BackToManager => Some(ViewerQuickActionId::BackToManager),
        ToolbarAction::Settings => None,
    }
}

const fn action_enclosing_group(act: ToolbarAction) -> Option<ViewerQuickActionId> {
    match act {
        ToolbarAction::ZoomIn
        | ToolbarAction::ZoomOut
        | ToolbarAction::ActualSize
        | ToolbarAction::FitWindow => Some(ViewerQuickActionId::ZoomGroup),
        ToolbarAction::FlipH
        | ToolbarAction::FlipV
        | ToolbarAction::RotateLeft
        | ToolbarAction::RotateRight
        | ToolbarAction::ResetRotate => Some(ViewerQuickActionId::ActionGroup),
        ToolbarAction::Prev | ToolbarAction::Fullscreen | ToolbarAction::Next => {
            Some(ViewerQuickActionId::NavGroup)
        }
        _ => None,
    }
}

const fn quick_id_to_actions(id: ViewerQuickActionId) -> &'static [ToolbarAction] {
    match id {
        ViewerQuickActionId::Separator => &[],
        ViewerQuickActionId::OpenFile => &[ToolbarAction::Open],
        ViewerQuickActionId::OpenFolder => &[ToolbarAction::OpenFolder],
        ViewerQuickActionId::Refresh => &[ToolbarAction::Refresh],
        ViewerQuickActionId::ZoomGroup => &[
            ToolbarAction::ZoomIn,
            ToolbarAction::ZoomOut,
            ToolbarAction::ActualSize,
            ToolbarAction::FitWindow,
        ],
        ViewerQuickActionId::ZoomIn => &[ToolbarAction::ZoomIn],
        ViewerQuickActionId::ZoomOut => &[ToolbarAction::ZoomOut],
        ViewerQuickActionId::ActualSize => &[ToolbarAction::ActualSize],
        ViewerQuickActionId::FitWindow => &[ToolbarAction::FitWindow],
        ViewerQuickActionId::ActionGroup => &[
            ToolbarAction::FlipH,
            ToolbarAction::FlipV,
            ToolbarAction::RotateLeft,
            ToolbarAction::RotateRight,
            ToolbarAction::ResetRotate,
        ],
        ViewerQuickActionId::FlipH => &[ToolbarAction::FlipH],
        ViewerQuickActionId::FlipV => &[ToolbarAction::FlipV],
        ViewerQuickActionId::NavGroup => &[
            ToolbarAction::Prev,
            ToolbarAction::Fullscreen,
            ToolbarAction::Next,
        ],
        ViewerQuickActionId::Prev => &[ToolbarAction::Prev],
        ViewerQuickActionId::Fullscreen => &[ToolbarAction::Fullscreen],
        ViewerQuickActionId::Next => &[ToolbarAction::Next],
        ViewerQuickActionId::RotateLeft => &[ToolbarAction::RotateLeft],
        ViewerQuickActionId::RotateRight => &[ToolbarAction::RotateRight],
        ViewerQuickActionId::ResetRotate => &[ToolbarAction::ResetRotate],
        ViewerQuickActionId::ViewSingle => &[ToolbarAction::ViewSingle],
        ViewerQuickActionId::ViewDual => &[ToolbarAction::ViewDual],
        ViewerQuickActionId::ViewManhwa => &[ToolbarAction::ViewManhwa],
        ViewerQuickActionId::ReaderOptions => &[ToolbarAction::ReaderOptions],
        ViewerQuickActionId::Filmstrip => &[ToolbarAction::Filmstrip],
        ViewerQuickActionId::ColorAdjust => &[ToolbarAction::ColorAdjust],
        ViewerQuickActionId::Inspector => &[ToolbarAction::Inspector],
        ViewerQuickActionId::Edit => &[ToolbarAction::Edit],
        ViewerQuickActionId::BackToManager => &[ToolbarAction::BackToManager],
    }
}

fn group_width(btn_count: usize, btn_w: f32, gap: f32) -> f32 {
    if btn_count == 0 {
        0.0
    } else {
        (btn_count as f32) * btn_w + ((btn_count - 1) as f32) * gap
    }
}

fn center_cluster_width(
    sub_counts: &[usize],
    has_overflow_btn: bool,
    btn_w: f32,
    gap: f32,
    sep_w: f32,
) -> f32 {
    let non_empty: Vec<usize> = sub_counts.iter().copied().filter(|&c| c > 0).collect();
    if non_empty.is_empty() && !has_overflow_btn {
        return 0.0;
    }
    let mut w = 0.0;
    for (idx, cnt) in non_empty.iter().enumerate() {
        if idx > 0 {
            w += gap + sep_w + gap;
        }
        w += group_width(*cnt, btn_w, gap);
    }
    if has_overflow_btn {
        if !non_empty.is_empty() {
            w += gap + sep_w + gap;
        }
        w += btn_w;
    }
    w
}

pub fn is_quick_action_visible(act: ToolbarAction, cfg: &ViewerQuickActionConfig) -> bool {
    match act {
        ToolbarAction::Open => cfg.show_left_open || cfg.contains(ViewerQuickActionId::OpenFile),
        ToolbarAction::Settings => true,
        _ => {
            action_to_quick_id(act).is_some_and(|qid| cfg.contains(qid))
                || action_enclosing_group(act).is_some_and(|gid| cfg.contains(gid))
        }
    }
}

/// Arrange visible center-cluster quick controls strictly following the user's `quick_cfg.active`
/// sequence, expandable Group items, and explicit `Separator` items.
fn ordered_center_groups(
    quick_cfg: &ViewerQuickActionConfig,
    hidden_actions: &[ToolbarAction],
) -> Vec<Vec<ToolbarAction>> {
    let mut out: Vec<Vec<ToolbarAction>> = Vec::new();
    let mut cur: Vec<ToolbarAction> = Vec::new();
    for &id in &quick_cfg.active {
        if id == ViewerQuickActionId::Separator {
            if !cur.is_empty() {
                out.push(cur);
                cur = Vec::new();
            }
            continue;
        }
        for &act in quick_id_to_actions(id) {
            if act == ToolbarAction::Open && quick_cfg.show_left_open {
                continue;
            }
            if !hidden_actions.contains(&act) {
                cur.push(act);
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn compute_quick_strip_x(
    row_rect: Rect,
    left_end_x: f32,
    right_start_x: f32,
    strip_w: f32,
    has_left: bool,
    align: QuickToolbarAlign,
) -> f32 {
    let min_x = if has_left {
        left_end_x + 4.0
    } else {
        row_rect.left()
    };
    let max_x = (right_start_x - 4.0 - strip_w).max(min_x);
    match align {
        QuickToolbarAlign::Left => min_x,
        QuickToolbarAlign::Center => (row_rect.center().x - strip_w * 0.5).clamp(min_x, max_x),
        QuickToolbarAlign::Right => max_x,
    }
}

/// Choose which enabled buttons auto-collapse 1-by-1 into the inline `...` overflow menu so the
/// remaining toolbar fits inside `row_width`. Unpinned items always collapse before prioritized
/// (`pinned`) items, while extreme narrow widths gracefully collapse prioritized items too so
/// nothing is rigidly locked or clipped off-screen.
pub fn resolve_toolbar_overflow_count(
    row_width: f32,
    quick_cfg: &ViewerQuickActionConfig,
) -> Vec<ToolbarAction> {
    let btn_w = TOOLBAR_BTN_SIZE;
    let gap = TOOLBAR_GAP;
    let sep_w = TOOLBAR_SEP_W;
    let mut unpinned_pool: Vec<ToolbarAction> = Vec::new();
    let mut pinned_pool: Vec<ToolbarAction> = Vec::new();
    for &act in &DEMOTION_ORDER {
        if act == ToolbarAction::Settings || !is_quick_action_visible(act, quick_cfg) {
            continue;
        }
        let is_prio =
            action_to_quick_id(act).is_some_and(|qid| quick_cfg.is_effectively_pinned(qid));
        if is_prio {
            pinned_pool.push(act);
        } else {
            unpinned_pool.push(act);
        }
    }
    let mut demotion_pool = unpinned_pool;
    demotion_pool.extend(pinned_pool);

    for k in 0..=demotion_pool.len() {
        let hidden = &demotion_pool[..k];
        let left_cnt = if quick_cfg.show_left_open && !hidden.contains(&ToolbarAction::Open) {
            1
        } else {
            0
        };
        let center_groups = ordered_center_groups(quick_cfg, hidden);
        let center_counts: Vec<usize> = center_groups.iter().map(Vec::len).collect();
        let rs_cnt = RIGHT_SETTINGS_GROUP
            .iter()
            .filter(|a| is_quick_action_visible(**a, quick_cfg) && !hidden.contains(a))
            .count();

        let left_w = group_width(left_cnt, btn_w, gap);
        let center_w = center_cluster_width(&center_counts, k > 0, btn_w, gap, sep_w);
        let right_w = group_width(rs_cnt, btn_w, gap);

        let inter_gaps = (if left_w > 0.0 && center_w > 0.0 {
            8.0
        } else {
            0.0
        }) + (if (left_w > 0.0 || center_w > 0.0) && right_w > 0.0 {
            8.0
        } else {
            0.0
        });

        if left_w + center_w + right_w + inter_gaps <= row_width {
            return hidden.to_vec();
        }
    }
    demotion_pool
}

struct ActionMeta {
    semantic_id: &'static str,
    label: &'static str,
    shortcut: &'static str,
    icon: Icon,
    active: bool,
    enabled: bool,
    value: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn describe_action(
    act: ToolbarAction,
    state: &ViewerState,
    prefs: &ViewerUiPrefs,
    show_color_panel: bool,
    reader_options_open: bool,
    workspace_menu_open: bool,
    is_fullscreen: bool,
    dialog_open: bool,
) -> ActionMeta {
    let has_playlist = !state.playlist.is_empty();
    let has_img = state.image_info.is_some();
    let rot_active = state.rotation_deg.rem_euclid(360) != 0;
    let is_single = state.view_mode == ViewerViewMode::Single;
    let is_actual_100 = is_single
        && !state.fit_to_window
        && (state.zoom - 1.0).abs() < 1e-3
        && state.pan_x.abs() < 1e-3
        && state.pan_y.abs() < 1e-3;
    let is_default_fit = state.fit_to_window
        && (state.zoom - 1.0).abs() < 1e-3
        && state.pan_x.abs() < 1e-3
        && state.pan_y.abs() < 1e-3;

    match act {
        ToolbarAction::Open => ActionMeta {
            semantic_id: "btn-open",
            label: "Open Image File",
            shortcut: "Ctrl+O",
            icon: Icon::OpenFile,
            active: false,
            enabled: !dialog_open,
            value: None,
        },
        ToolbarAction::OpenFolder => ActionMeta {
            semantic_id: "btn-open-folder",
            label: "Open Folder",
            shortcut: "Ctrl+Shift+O",
            icon: Icon::FolderOpen,
            active: false,
            enabled: !dialog_open,
            value: None,
        },
        ToolbarAction::Refresh => ActionMeta {
            semantic_id: "btn-refresh",
            label: "Refresh",
            shortcut: "F5",
            icon: Icon::Refresh,
            active: false,
            enabled: !dialog_open && (state.current_path.is_some() || has_playlist),
            value: None,
        },
        ToolbarAction::ZoomIn => ActionMeta {
            semantic_id: "btn-zoom-in",
            label: "Zoom In",
            shortcut: "+",
            icon: Icon::ZoomIn,
            active: false,
            enabled: true,
            value: None,
        },
        ToolbarAction::ZoomOut => ActionMeta {
            semantic_id: "btn-zoom-out",
            label: "Zoom Out",
            shortcut: "-",
            icon: Icon::ZoomOut,
            active: false,
            enabled: true,
            value: None,
        },
        ToolbarAction::ActualSize => ActionMeta {
            semantic_id: "btn-actual-size",
            label: "Actual Size (100%)",
            shortcut: "1",
            icon: Icon::ActualSize,
            active: is_actual_100,
            enabled: has_img && is_single,
            value: None,
        },
        ToolbarAction::FitWindow => ActionMeta {
            semantic_id: "btn-reset-view",
            label: "Fit to Window",
            shortcut: "0 / R",
            icon: Icon::FitView,
            active: is_default_fit,
            enabled: true,
            value: Some(format!("{:.2}", state.zoom)),
        },
        ToolbarAction::FlipH => ActionMeta {
            semantic_id: "btn-flip-h",
            label: "Flip Horizontal",
            shortcut: "H",
            icon: Icon::FlipHorizontal,
            active: state.flip_h,
            enabled: has_img,
            value: None,
        },
        ToolbarAction::FlipV => ActionMeta {
            semantic_id: "btn-flip-v",
            label: "Flip Vertical",
            shortcut: "V",
            icon: Icon::FlipVertical,
            active: state.flip_v,
            enabled: has_img,
            value: None,
        },
        ToolbarAction::Prev => ActionMeta {
            semantic_id: "btn-prev",
            label: "Previous Page / Spread",
            shortcut: "Left",
            icon: Icon::ChevronLeft,
            active: false,
            enabled: has_playlist,
            value: None,
        },
        ToolbarAction::Fullscreen => ActionMeta {
            semantic_id: "btn-fullscreen",
            label: if is_fullscreen {
                "Exit Fullscreen"
            } else {
                "Fullscreen"
            },
            shortcut: "F11",
            icon: if is_fullscreen {
                Icon::FullscreenExit
            } else {
                Icon::Fullscreen
            },
            active: is_fullscreen,
            enabled: true,
            value: None,
        },
        ToolbarAction::Next => ActionMeta {
            semantic_id: "btn-next",
            label: "Next Page / Spread",
            shortcut: "Right",
            icon: Icon::ChevronRight,
            active: false,
            enabled: has_playlist,
            value: None,
        },
        ToolbarAction::RotateLeft => ActionMeta {
            semantic_id: "btn-rotate-left",
            label: "Rotate Left 90°",
            shortcut: "[ / Ctrl+L",
            icon: Icon::RotateLeft,
            active: false,
            enabled: has_img && state.view_mode != ViewerViewMode::Vertical,
            value: None,
        },
        ToolbarAction::RotateRight => ActionMeta {
            semantic_id: "btn-rotate-right",
            label: "Rotate Right 90°",
            shortcut: "] / Ctrl+R",
            icon: Icon::RotateRight,
            active: false,
            enabled: has_img && state.view_mode != ViewerViewMode::Vertical,
            value: None,
        },
        ToolbarAction::ResetRotate => ActionMeta {
            semantic_id: "btn-reset-rotate",
            label: "Reset Rotation",
            shortcut: "Shift+R",
            icon: Icon::ResetRotate,
            active: false,
            enabled: has_img && rot_active,
            value: Some(format!("{}", state.rotation_deg)),
        },
        ToolbarAction::Filmstrip => ActionMeta {
            semantic_id: "btn-filmstrip",
            label: "Thumbnail Filmstrip",
            shortcut: "F",
            icon: Icon::Filmstrip,
            active: prefs.show_filmstrip,
            enabled: true,
            value: Some(
                if prefs.show_filmstrip {
                    "visible"
                } else {
                    "hidden"
                }
                .to_owned(),
            ),
        },
        ToolbarAction::ViewSingle => ActionMeta {
            semantic_id: "btn-view-single",
            label: "Single Page View",
            shortcut: "S",
            icon: Icon::ViewSingle,
            active: state.view_mode == ViewerViewMode::Single,
            enabled: true,
            value: Some(state.view_mode.as_str().to_owned()),
        },
        ToolbarAction::ViewDual => ActionMeta {
            semantic_id: "btn-view-dual",
            label: "Dual Page Spread (Manga Style)",
            shortcut: "D",
            icon: Icon::ViewDual,
            active: state.view_mode == ViewerViewMode::Dual,
            enabled: true,
            value: Some(if state.manga_rtl { "rtl" } else { "ltr" }.to_owned()),
        },
        ToolbarAction::ViewManhwa => ActionMeta {
            semantic_id: "btn-view-manhwa",
            label: "Vertical Strip (Manhwa Style)",
            shortcut: "M",
            icon: Icon::ViewManhwa,
            active: state.view_mode == ViewerViewMode::Vertical,
            enabled: true,
            value: Some(state.manhwa_fit_mode.as_str().to_owned()),
        },
        ToolbarAction::ReaderOptions => ActionMeta {
            semantic_id: "btn-reader-options",
            label: "Manga / Manhwa Reader Options",
            shortcut: "G",
            icon: Icon::Sliders,
            active: reader_options_open,
            enabled: true,
            value: None,
        },
        ToolbarAction::ColorAdjust => ActionMeta {
            semantic_id: "btn-color-adjust",
            label: "Color & Light Panel",
            shortcut: "A",
            icon: Icon::ColorTune,
            active: show_color_panel,
            enabled: true,
            value: None,
        },
        ToolbarAction::Inspector => ActionMeta {
            semantic_id: "btn-info",
            label: "Image Inspector",
            shortcut: "I",
            icon: Icon::Info,
            active: prefs.show_inspector,
            enabled: true,
            value: None,
        },
        ToolbarAction::Edit => ActionMeta {
            semantic_id: "btn-edit",
            label: "Edit Image",
            shortcut: "E",
            icon: Icon::Edit,
            active: false,
            enabled: !dialog_open && state.current_path.is_some(),
            value: None,
        },
        ToolbarAction::BackToManager => ActionMeta {
            semantic_id: "btn-back-manager",
            label: "Back to Photon Manager",
            shortcut: "",
            icon: Icon::ArrowLeft,
            active: false,
            enabled: true,
            value: None,
        },
        ToolbarAction::Settings => ActionMeta {
            semantic_id: "btn-appearance",
            label: "Appearance & Settings",
            shortcut: "",
            icon: Icon::Settings,
            active: workspace_menu_open || prefs.show_settings_dialog,
            enabled: true,
            value: None,
        },
    }
}

fn emit_intent(
    act: ToolbarAction,
    state: &ViewerState,
    effective_pixel_scale: f32,
    button_rect: Rect,
    intents: &mut Vec<ViewerUiIntent>,
) {
    let anchor_pos = Pos2::new(button_rect.left(), button_rect.bottom() + 4.0);
    let make_zoom = |factor: f32| -> ViewerCommand {
        if state.view_mode == ViewerViewMode::Vertical {
            ViewerCommand::ZoomBy { factor }
        } else if state.fit_to_window {
            ViewerCommand::SetZoom {
                zoom: (effective_pixel_scale.max(0.01) * factor).clamp(0.05, 64.0),
            }
        } else {
            ViewerCommand::ZoomBy { factor }
        }
    };
    match act {
        ToolbarAction::Open => intents.push(ViewerUiIntent::OpenDialogRequested),
        ToolbarAction::OpenFolder => intents.push(ViewerUiIntent::OpenFolderDialogRequested),
        ToolbarAction::Refresh => intents.push(ViewerUiIntent::RefreshRequested),
        ToolbarAction::ZoomIn => intents.push(ViewerUiIntent::Domain(make_zoom(1.25))),
        ToolbarAction::ZoomOut => intents.push(ViewerUiIntent::Domain(make_zoom(0.8))),
        ToolbarAction::ActualSize => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::SetActualSize));
        }
        ToolbarAction::FitWindow => intents.push(ViewerUiIntent::Domain(ViewerCommand::ResetView)),
        ToolbarAction::FlipH => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::FlipHorizontal));
        }
        ToolbarAction::FlipV => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::FlipVertical));
        }
        ToolbarAction::Prev => intents.push(ViewerUiIntent::Domain(ViewerCommand::Previous)),
        ToolbarAction::Fullscreen => intents.push(ViewerUiIntent::ToggleFullscreen),
        ToolbarAction::Next => intents.push(ViewerUiIntent::Domain(ViewerCommand::Next)),
        ToolbarAction::RotateLeft => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::RotateLeft));
        }
        ToolbarAction::RotateRight => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::RotateRight));
        }
        ToolbarAction::ResetRotate => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::ResetRotation));
        }
        ToolbarAction::Filmstrip => intents.push(ViewerUiIntent::ToggleFilmstrip),
        ToolbarAction::ViewSingle => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::SetViewMode {
                mode: ViewerViewMode::Single,
            }))
        }
        ToolbarAction::ViewDual => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::SetViewMode {
                mode: ViewerViewMode::Dual,
            }))
        }
        ToolbarAction::ViewManhwa => {
            intents.push(ViewerUiIntent::Domain(ViewerCommand::SetViewMode {
                mode: ViewerViewMode::Vertical,
            }))
        }
        ToolbarAction::ReaderOptions => intents.push(ViewerUiIntent::ReaderOptionsClicked {
            anchor: anchor_pos,
            button_rect,
        }),
        ToolbarAction::ColorAdjust => intents.push(ViewerUiIntent::ToggleColorPanel),
        ToolbarAction::Inspector => intents.push(ViewerUiIntent::ToggleInspector),
        ToolbarAction::Edit => intents.push(ViewerUiIntent::EditImageRequested),
        ToolbarAction::BackToManager => intents.push(ViewerUiIntent::BackToManagerRequested),
        ToolbarAction::Settings => intents.push(ViewerUiIntent::WorkspaceMenuClicked {
            anchor: anchor_pos,
            button_rect,
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_toolbar_btn(
    ui: &mut Ui,
    act: ToolbarAction,
    state: &ViewerState,
    prefs: &ViewerUiPrefs,
    show_color_panel: bool,
    reader_options_open: bool,
    workspace_menu_open: bool,
    is_fullscreen: bool,
    dialog_open: bool,
    effective_pixel_scale: f32,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ViewerUiIntent>,
) -> egui::Response {
    let meta = describe_action(
        act,
        state,
        prefs,
        show_color_panel,
        reader_options_open,
        workspace_menu_open,
        is_fullscreen,
        dialog_open,
    );
    let tooltip = if meta.shortcut.is_empty() {
        meta.label.to_owned()
    } else {
        format!("{} ({})", meta.label, meta.shortcut)
    };
    let resp = toolbar_icon_button(
        ui,
        meta.icon,
        meta.active,
        meta.enabled,
        &tooltip,
        TOOLBAR_BTN_SIZE,
    );
    semantics.record_response(
        meta.semantic_id,
        "button",
        meta.label,
        &resp,
        meta.active,
        meta.value,
    );
    if resp.clicked() {
        emit_intent(act, state, effective_pixel_scale, resp.rect, intents);
    }
    resp
}

#[allow(clippy::too_many_arguments)]
pub fn render_top_bar(
    ui: &mut Ui,
    state: &ViewerState,
    prefs: &ViewerUiPrefs,
    quick_cfg: &ViewerQuickActionConfig,
    show_color_panel: bool,
    reader_options_open: bool,
    workspace_menu_open: bool,
    is_fullscreen: bool,
    dialog_open: bool,
    effective_pixel_scale: f32,
    zone: Rect,
    visible: bool,
    overflow_open: &mut bool,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ViewerUiIntent>,
) {
    if !visible {
        *overflow_open = false;
        semantics.push(ViewportSemanticNode {
            id: "viewer-toolbar".to_owned(),
            role: "toolbar".to_owned(),
            label: "Viewer Toolbar".to_owned(),
            rect: Some(zone),
            enabled: false,
            selected: false,
            visible: false,
            value: Some("auto_hidden".to_owned()),
        });
        return;
    }

    let ctx = ui.ctx().clone();
    let pal = active_palette(&ctx);
    let frame = Frame::NONE
        .fill(pal.bg_surface.gamma_multiply(0.97))
        .inner_margin(Margin::symmetric(10, 4))
        .stroke(Stroke::new(1.0, pal.border));

    let mut overflow_anchor: Option<Pos2> = None;
    let mut overflow_trigger_rect: Option<Rect> = None;
    let mut hidden_actions: Vec<ToolbarAction> = Vec::new();

    let area_resp = egui::Area::new(Id::unique("viewer_toolbar"))
        .order(Order::Middle)
        .fixed_pos(zone.min)
        .constrain(false)
        .movable(false)
        .show(&ctx, |ui| {
            frame.show(ui, |ui| {
                let inner_w = (zone.width() - 20.0).max(1.0);
                let inner_h = (zone.height() - 8.0).max(1.0);
                ui.set_min_size(egui::vec2(inner_w, inner_h));
                ui.set_max_size(egui::vec2(inner_w, inner_h));
                let row_rect = ui.available_rect_before_wrap();

                hidden_actions = resolve_toolbar_overflow_count(row_rect.width(), quick_cfg);
                let is_visible = |act: ToolbarAction| {
                    is_quick_action_visible(act, quick_cfg) && !hidden_actions.contains(&act)
                };

                if hidden_actions.is_empty() {
                    *overflow_open = false;
                }

                ui.add_enabled_ui(!dialog_open, |ui| {
                    ui.spacing_mut().item_spacing.x = TOOLBAR_GAP;

                    // 1. Optional Pinned Left Open File button
                    let mut left_end_x = row_rect.left();
                    let show_left =
                        quick_cfg.show_left_open && !hidden_actions.contains(&ToolbarAction::Open);
                    if show_left {
                        ui.scope_builder(UiBuilder::new().max_rect(row_rect), |ui| {
                            ui.horizontal_centered(|ui| {
                                for act in LEFT_GROUP {
                                    let r = render_toolbar_btn(
                                        ui,
                                        act,
                                        state,
                                        prefs,
                                        show_color_panel,
                                        reader_options_open,
                                        workspace_menu_open,
                                        is_fullscreen,
                                        dialog_open,
                                        effective_pixel_scale,
                                        semantics,
                                        intents,
                                    );
                                    left_end_x = r.rect.right();
                                }
                            });
                        });
                    }

                    // 2. Right: Only Settings stays pinned on the far right edge!
                    let mut right_start_x = row_rect.right();
                    let visible_settings: Vec<ToolbarAction> = RIGHT_SETTINGS_GROUP
                        .iter()
                        .copied()
                        .filter(|a| is_visible(*a))
                        .collect();
                    if !visible_settings.is_empty() {
                        ui.scope_builder(UiBuilder::new().max_rect(row_rect), |ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                for act in visible_settings.into_iter().rev() {
                                    let r = render_toolbar_btn(
                                        ui,
                                        act,
                                        state,
                                        prefs,
                                        show_color_panel,
                                        reader_options_open,
                                        workspace_menu_open,
                                        is_fullscreen,
                                        dialog_open,
                                        effective_pixel_scale,
                                        semantics,
                                        intents,
                                    );
                                    right_start_x = r.rect.left();
                                }
                            });
                        });
                    }

                    // 3. Center Quick Controls following `quick_cfg.active` order around `Nav` (`Prev | Fullscreen | Next`)
                    let center_groups = ordered_center_groups(quick_cfg, &hidden_actions);
                    let center_counts: Vec<usize> = center_groups.iter().map(Vec::len).collect();
                    let has_overflow = !hidden_actions.is_empty();
                    let center_w = center_cluster_width(
                        &center_counts,
                        has_overflow,
                        TOOLBAR_BTN_SIZE,
                        TOOLBAR_GAP,
                        TOOLBAR_SEP_W,
                    );
                    if center_w > 0.0 {
                        let ideal_x = compute_quick_strip_x(
                            row_rect,
                            left_end_x,
                            right_start_x,
                            center_w,
                            show_left,
                            quick_cfg.align,
                        );
                        let center_rect = Rect::from_min_max(
                            Pos2::new(ideal_x, row_rect.top()),
                            Pos2::new(
                                (ideal_x + center_w).min(row_rect.right()),
                                row_rect.bottom(),
                            ),
                        );
                        ui.scope_builder(UiBuilder::new().max_rect(center_rect), |ui| {
                            ui.horizontal_centered(|ui| {
                                let mut need_sep = false;
                                for grp in &center_groups {
                                    if grp.is_empty() {
                                        continue;
                                    }
                                    if need_sep {
                                        toolbar_separator_sized(ui, TOOLBAR_SEP_W, TOOLBAR_SEP_H);
                                    }
                                    for &act in grp {
                                        render_toolbar_btn(
                                            ui,
                                            act,
                                            state,
                                            prefs,
                                            show_color_panel,
                                            reader_options_open,
                                            workspace_menu_open,
                                            is_fullscreen,
                                            dialog_open,
                                            effective_pixel_scale,
                                            semantics,
                                            intents,
                                        );
                                    }
                                    need_sep = true;
                                }
                                if has_overflow {
                                    if need_sep {
                                        toolbar_separator_sized(ui, TOOLBAR_SEP_W, TOOLBAR_SEP_H);
                                    }
                                    let more_r = toolbar_icon_button(
                                        ui,
                                        Icon::MoreHorizontal,
                                        *overflow_open,
                                        !dialog_open,
                                        "More Toolbar Controls",
                                        TOOLBAR_BTN_SIZE,
                                    );
                                    semantics.record_response(
                                        "btn-overflow",
                                        "button",
                                        "More Toolbar Controls",
                                        &more_r,
                                        *overflow_open,
                                        Some(format!("{}", hidden_actions.len())),
                                    );
                                    if more_r.clicked() {
                                        *overflow_open = !*overflow_open;
                                    }
                                    overflow_trigger_rect = Some(more_r.rect);
                                    overflow_anchor = Some(Pos2::new(
                                        more_r.rect.left(),
                                        more_r.rect.bottom() + 4.0,
                                    ));
                                }
                            });
                        });
                    }
                });
            });
        });
    if !dialog_open {
        ctx.move_to_top(area_resp.response.layer_id);
    }

    if *overflow_open
        && let Some(anchor) = overflow_anchor
        && !hidden_actions.is_empty()
    {
        let metas: Vec<(ToolbarAction, ActionMeta)> = hidden_actions
            .iter()
            .copied()
            .map(|act| {
                (
                    act,
                    describe_action(
                        act,
                        state,
                        prefs,
                        show_color_panel,
                        reader_options_open,
                        workspace_menu_open,
                        is_fullscreen,
                        dialog_open,
                    ),
                )
            })
            .collect();
        let entries: Vec<PopupMenuEntry<'_>> = metas
            .iter()
            .map(|(_, m)| {
                PopupMenuEntry::Item(PopupMenuItem {
                    id: m.semantic_id,
                    label: m.label,
                    shortcut: m.shortcut,
                    icon: Some(m.icon),
                    enabled: m.enabled,
                    danger: false,
                    active: m.active,
                })
            })
            .collect();
        let ov_out = popup_menu_with_options(
            &ctx,
            "toolbar_overflow",
            anchor,
            &entries,
            overflow_open,
            PopupMenuOptions {
                trigger_rect: overflow_trigger_rect,
                trailing_check: true,
                stay_open_ids: &[
                    "btn-flip-h",
                    "btn-flip-v",
                    "btn-filmstrip",
                    "btn-color-adjust",
                    "btn-info",
                ],
            },
        );
        if let Some(clicked_id) = ov_out.clicked_id
            && let Some((act, _)) = metas.into_iter().find(|(_, m)| m.semantic_id == clicked_id)
        {
            let trig_r =
                overflow_trigger_rect.unwrap_or(Rect::from_min_size(anchor, egui::Vec2::ZERO));
            emit_intent(act, state, effective_pixel_scale, trig_r, intents);
        }
    }

    semantics.push(ViewportSemanticNode {
        id: "viewer-toolbar".to_owned(),
        role: "toolbar".to_owned(),
        label: "Viewer Toolbar".to_owned(),
        rect: Some(area_resp.response.rect),
        enabled: !dialog_open,
        selected: false,
        visible: true,
        value: Some(format!("overflow={}", hidden_actions.len())),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_startup_width_has_zero_toolbar_overflow() {
        let cfg = ViewerQuickActionConfig::default();
        // Compact center strip with Edit & Groups fits comfortably at wide widths.
        assert!(resolve_toolbar_overflow_count(720.0, &cfg).is_empty());
    }

    #[test]
    fn toolbar_overflows_unpinned_first_then_pinned_at_extreme_narrow_width() {
        let mut cfg = ViewerQuickActionConfig::default();
        assert!(resolve_toolbar_overflow_count(950.0, &cfg).is_empty());

        // Mid-narrow width (`480 pt`): unpinned `Inspector` collapses while default-pinned
        // `BackToManager`, `Prev`, `Fullscreen`, `Next` remain visible!
        let hidden_mid = resolve_toolbar_overflow_count(480.0, &cfg);
        assert!(hidden_mid.contains(&ToolbarAction::Inspector));
        assert!(!hidden_mid.contains(&ToolbarAction::BackToManager));
        assert!(!hidden_mid.contains(&ToolbarAction::Prev));
        assert!(!hidden_mid.contains(&ToolbarAction::Fullscreen));
        assert!(!hidden_mid.contains(&ToolbarAction::Next));

        // Moving `Inspector` into `pinned` keeps `Inspector` visible while unpinned items collapse.
        cfg.pinned.push(ViewerQuickActionId::Inspector);
        let hidden_pin = resolve_toolbar_overflow_count(480.0, &cfg);
        assert!(!hidden_pin.contains(&ToolbarAction::Inspector));
        assert!(hidden_pin.contains(&ToolbarAction::ReaderOptions));

        // Progressive monotonic collapsing across widths; even pinned items collapse at ultra-narrow widths.
        let mut counts = Vec::new();
        for w in (100..=660).step_by(20) {
            counts.push(resolve_toolbar_overflow_count(w as f32, &cfg).len());
        }
        assert!(counts.windows(2).all(|p| p[0] >= p[1]));
        let hidden_tiny = resolve_toolbar_overflow_count(90.0, &cfg);
        assert!(hidden_tiny.contains(&ToolbarAction::Prev));
    }

    #[test]
    fn ordered_center_groups_follow_quick_action_order_without_hardcoded_locks() {
        let cfg = ViewerQuickActionConfig {
            align: QuickToolbarAlign::Right,
            show_left_open: false,
            active: vec![
                ViewerQuickActionId::OpenFile,
                ViewerQuickActionId::OpenFolder,
                ViewerQuickActionId::Separator,
                ViewerQuickActionId::Inspector,
                ViewerQuickActionId::Refresh,
                ViewerQuickActionId::BackToManager,
            ],
            pinned: vec![ViewerQuickActionId::BackToManager],
        };
        assert!(!is_quick_action_visible(ToolbarAction::Prev, &cfg));
        assert!(!is_quick_action_visible(ToolbarAction::Fullscreen, &cfg));
        assert!(!is_quick_action_visible(ToolbarAction::Next, &cfg));
        let groups = ordered_center_groups(&cfg, &[]);
        assert_eq!(groups.len(), 2);
        let flat: Vec<ToolbarAction> = groups.into_iter().flatten().collect();
        assert_eq!(
            flat,
            vec![
                ToolbarAction::Open,
                ToolbarAction::OpenFolder,
                ToolbarAction::Inspector,
                ToolbarAction::Refresh,
                ToolbarAction::BackToManager,
            ]
        );

        let row = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 32.0));
        let lx = compute_quick_strip_x(row, 40.0, 760.0, 200.0, false, QuickToolbarAlign::Left);
        let cx = compute_quick_strip_x(row, 40.0, 760.0, 200.0, true, QuickToolbarAlign::Center);
        let rx = compute_quick_strip_x(row, 40.0, 760.0, 200.0, true, QuickToolbarAlign::Right);
        assert_eq!(lx, 0.0);
        assert_eq!(cx, 300.0);
        assert_eq!(rx, 556.0);
    }
}
