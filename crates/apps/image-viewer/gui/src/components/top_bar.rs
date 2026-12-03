//! App-local Viewer top toolbar with progressive 1-by-1 smart overflow collapsing,
//! customizable ungrouped action order, per-item keep-visible priority, optional left Open
//! button, and inline `...` overflow menu.

use comp_egui_kit::{
    DesignTokens, Icon, OwnedPopupMenuEntry, OwnedPopupMenuItem, PopupMenuOptions, active_palette,
    owned_popup_menu_with_options, toolbar_icon_button, toolbar_separator_sized,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{CornerRadius, Frame, Id, Margin, Order, Pos2, Rect, Sense, Stroke, Ui, UiBuilder};
use fw_protocol::QuickSlotToken;
use fw_protocol::plugin::{PluginActionTargetRequirement, PluginActionTrigger, PluginTargetApp};
use viewer_protocol::{
    HudAnchor, ToolbarConfig, ToolbarIconSize, ToolbarPlacement, ViewerCommand,
    ViewerQuickActionConfig, ViewerQuickActionId, ViewerQuickSlot, ViewerState, ViewerViewMode,
    plugin_contrib_id,
};

use super::ViewerUiIntent;
use crate::ui_prefs::ViewerUiPrefs;

const TOOLBAR_GAP: f32 = 2.0;
const TOOLBAR_SEP_W: f32 = 4.0;
const TOOLBAR_SEP_H: f32 = 16.0;

/// Derived toolbar geometry for one configured size. Single source of truth so the bar height,
/// button side, overflow math and every `DesignTokens::TOOLBAR_HEIGHT` consumer move together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarMetrics {
    pub button_side: f32,
    pub bar_height: f32,
    pub gap: f32,
    pub sep_w: f32,
    pub sep_h: f32,
    /// Outer frame inset on each side (`Margin::symmetric(10, 4)`).
    pub h_pad: f32,
    pub v_pad: f32,
}

impl ToolbarMetrics {
    pub const fn from_icon_size(size: ToolbarIconSize) -> Self {
        let button_side = size.button_side_pt();
        // Bar height keeps the shipped 36 pt look at the default size and grows for larger buttons.
        let needed = button_side + 8.0;
        let bar_height = if needed > DesignTokens::TOOLBAR_HEIGHT {
            needed
        } else {
            DesignTokens::TOOLBAR_HEIGHT
        };
        Self {
            button_side,
            bar_height,
            gap: TOOLBAR_GAP,
            sep_w: TOOLBAR_SEP_W,
            sep_h: TOOLBAR_SEP_H,
            h_pad: 10.0,
            v_pad: 4.0,
        }
    }
}

impl Default for ToolbarMetrics {
    fn default() -> Self {
        Self::from_icon_size(ToolbarIconSize::default())
    }
}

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
    Info,
    Inspector,
    QuickEdit,
    Edit,
    Print,
    BackToManager,
    Settings,
}

// Progressive 1-by-1 demotion priority order (unpinned actions collapse first in this order,
// followed by prioritized (`pinned`) actions if extreme narrow widths require further hiding).
const DEMOTION_ORDER: [ToolbarAction; 27] = [
    ToolbarAction::ReaderOptions,
    ToolbarAction::Print,
    ToolbarAction::Inspector,
    ToolbarAction::Info,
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
    ToolbarAction::QuickEdit,
    ToolbarAction::BackToManager,
    ToolbarAction::Fullscreen,
    ToolbarAction::Prev,
    ToolbarAction::Next,
    ToolbarAction::Open,
];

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
        ToolbarAction::Info => Some(ViewerQuickActionId::Info),
        ToolbarAction::Inspector => Some(ViewerQuickActionId::Inspector),
        ToolbarAction::Edit => Some(ViewerQuickActionId::Edit),
        ToolbarAction::QuickEdit => Some(ViewerQuickActionId::QuickEdit),
        ToolbarAction::Print => Some(ViewerQuickActionId::Print),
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
        ToolbarAction::ViewSingle
        | ToolbarAction::ViewDual
        | ToolbarAction::ViewManhwa
        | ToolbarAction::ReaderOptions => Some(ViewerQuickActionId::ViewModeGroup),
        _ => None,
    }
}

const fn quick_id_to_actions(id: ViewerQuickActionId) -> &'static [ToolbarAction] {
    match id {
        ViewerQuickActionId::Separator | ViewerQuickActionId::Spring => &[],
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
        ViewerQuickActionId::ViewModeGroup => &[
            ToolbarAction::ViewSingle,
            ToolbarAction::ViewManhwa,
            ToolbarAction::ViewDual,
            ToolbarAction::ReaderOptions,
        ],
        ViewerQuickActionId::ViewSingle => &[ToolbarAction::ViewSingle],
        ViewerQuickActionId::ViewDual => &[ToolbarAction::ViewDual],
        ViewerQuickActionId::ViewManhwa => &[ToolbarAction::ViewManhwa],
        ViewerQuickActionId::ReaderOptions => &[ToolbarAction::ReaderOptions],
        ViewerQuickActionId::Filmstrip => &[ToolbarAction::Filmstrip],
        ViewerQuickActionId::ColorAdjust => &[ToolbarAction::ColorAdjust],
        ViewerQuickActionId::Info => &[ToolbarAction::Info],
        ViewerQuickActionId::Inspector => &[ToolbarAction::Inspector],
        ViewerQuickActionId::Edit => &[ToolbarAction::Edit],
        ViewerQuickActionId::QuickEdit => &[ToolbarAction::QuickEdit],
        ViewerQuickActionId::Print => &[ToolbarAction::Print],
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

pub fn is_quick_action_visible(act: ToolbarAction, cfg: &ViewerQuickActionConfig) -> bool {
    match act {
        ToolbarAction::Settings => true,
        _ => {
            action_to_quick_id(act).is_some_and(|qid| cfg.contains(qid))
                || action_enclosing_group(act).is_some_and(|gid| cfg.contains(gid))
        }
    }
}

/// Projected plugin quick-action descriptor rendered identically alongside built-in toolbar slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginToolbarItem {
    pub slot_token: QuickSlotToken,
    pub unique_id: String,
    pub plugin_id: String,
    pub action_id: String,
    pub hook: Option<String>,
    pub panel_id: Option<String>,
    pub target_panel_unique_id: Option<String>,
    pub opens_settings: bool,
    pub label: String,
    pub shortcut: String,
    pub icon: Icon,
    pub active: bool,
    pub enabled: bool,
    pub default_visible: bool,
}

pub fn plugin_target_satisfied(state: &ViewerState, req: PluginActionTargetRequirement) -> bool {
    match req {
        PluginActionTargetRequirement::None => true,
        PluginActionTargetRequirement::ActiveFile
        | PluginActionTargetRequirement::ActiveDocument
        | PluginActionTargetRequirement::Selection => state.current_path.is_some(),
        PluginActionTargetRequirement::RegularFile => state
            .current_path
            .as_deref()
            .is_some_and(|p| !p.contains("://")),
    }
}

pub fn collect_plugin_toolbar_items(
    state: &ViewerState,
    open_plugin_panels: &[String],
) -> Vec<PluginToolbarItem> {
    let Some(catalog) = state.plugin_catalog.as_ref() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for plugin in catalog.available_plugins() {
        for qa in &plugin.contributions.quick_actions {
            if !qa.apps.is_empty() && !qa.apps.contains(&PluginTargetApp::Viewer) {
                continue;
            }
            let (target_panel_unique_id, action_id, hook, panel_id, opens_settings, active) =
                match &qa.trigger {
                    PluginActionTrigger::TogglePanel { panel_id } => {
                        let puid = plugin_contrib_id(&plugin.id, panel_id);
                        let is_open = open_plugin_panels.iter().any(|p| p == &puid);
                        (
                            Some(puid),
                            qa.id.clone(),
                            None,
                            Some(panel_id.clone()),
                            false,
                            is_open,
                        )
                    }
                    PluginActionTrigger::RunAction { action_id, hook }
                    | PluginActionTrigger::OpenActionDialog {
                        action_id, hook, ..
                    } => (
                        None,
                        if action_id.is_empty() {
                            qa.id.clone()
                        } else {
                            action_id.clone()
                        },
                        hook.clone(),
                        None,
                        false,
                        false,
                    ),
                    PluginActionTrigger::OpenSettings => {
                        (None, qa.id.clone(), None, None, true, false)
                    }
                };
            items.push(PluginToolbarItem {
                slot_token: QuickSlotToken::new(&plugin.id, &qa.id),
                unique_id: plugin_contrib_id(&plugin.id, &qa.id),
                plugin_id: plugin.id.clone(),
                action_id,
                hook,
                panel_id,
                target_panel_unique_id,
                opens_settings,
                label: qa.label.clone(),
                shortcut: qa.shortcut.clone().unwrap_or_default(),
                icon: qa
                    .icon
                    .as_deref()
                    .and_then(Icon::from_token)
                    .unwrap_or(Icon::Grid),
                active,
                enabled: plugin_target_satisfied(state, qa.requires_target),
                default_visible: qa.default_visible,
            });
        }
    }
    items
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopBarToken {
    Builtin(ToolbarAction),
    Plugin(usize),
}

pub use comp_egui_kit::toolbar_layout::ToolbarSlot;

fn to_toolbar_entries(
    quick_cfg: &ViewerQuickActionConfig,
    plugin_items: &[PluginToolbarItem],
) -> Vec<comp_egui_kit::ToolbarEntry<TopBarToken>> {
    let mut entries = Vec::new();
    let mut included_plugins = vec![false; plugin_items.len()];
    for slot in &quick_cfg.active {
        match slot {
            ViewerQuickSlot::Builtin(ViewerQuickActionId::Separator) => {
                entries.push(comp_egui_kit::ToolbarEntry::Separator);
            }
            ViewerQuickSlot::Builtin(ViewerQuickActionId::Spring) => {
                entries.push(comp_egui_kit::ToolbarEntry::Spring);
            }
            ViewerQuickSlot::Builtin(id) => {
                for &act in quick_id_to_actions(*id) {
                    entries.push(comp_egui_kit::ToolbarEntry::Action(TopBarToken::Builtin(
                        act,
                    )));
                }
            }
            ViewerQuickSlot::Plugin(tok) => {
                if let Some((idx, _)) = plugin_items
                    .iter()
                    .enumerate()
                    .find(|(_, item)| &item.slot_token == tok)
                {
                    included_plugins[idx] = true;
                    entries.push(comp_egui_kit::ToolbarEntry::Action(TopBarToken::Plugin(
                        idx,
                    )));
                }
            }
        }
    }
    for (idx, item) in plugin_items.iter().enumerate() {
        if item.default_visible && !included_plugins[idx] {
            entries.push(comp_egui_kit::ToolbarEntry::Action(TopBarToken::Plugin(
                idx,
            )));
        }
    }
    entries
}

/// Resolve `quick_cfg.active` (+ enabled plugin quick actions) into render slots.
fn ordered_toolbar_slots_with_plugins(
    quick_cfg: &ViewerQuickActionConfig,
    plugin_items: &[PluginToolbarItem],
    hidden_tokens: &[TopBarToken],
) -> Vec<ToolbarSlot<TopBarToken>> {
    let entries = to_toolbar_entries(quick_cfg, plugin_items);
    comp_egui_kit::build_toolbar_slots(&entries, hidden_tokens)
}

#[cfg(test)]
fn ordered_toolbar_slots(
    quick_cfg: &ViewerQuickActionConfig,
    hidden_actions: &[ToolbarAction],
) -> Vec<ToolbarSlot<ToolbarAction>> {
    let entries: Vec<comp_egui_kit::ToolbarEntry<ToolbarAction>> = quick_cfg
        .active
        .iter()
        .flat_map(|slot| match slot {
            ViewerQuickSlot::Builtin(ViewerQuickActionId::Separator) => {
                vec![comp_egui_kit::ToolbarEntry::Separator]
            }
            ViewerQuickSlot::Builtin(ViewerQuickActionId::Spring) => {
                vec![comp_egui_kit::ToolbarEntry::Spring]
            }
            ViewerQuickSlot::Builtin(id) => quick_id_to_actions(*id)
                .iter()
                .map(|&act| comp_egui_kit::ToolbarEntry::Action(act))
                .collect(),
            ViewerQuickSlot::Plugin(_) => Vec::new(),
        })
        .collect();
    comp_egui_kit::build_toolbar_slots(&entries, hidden_actions)
}

/// Width of everything in the row except the flexible springs.
fn fixed_slot_width<A>(
    slots: &[ToolbarSlot<A>],
    overflow_button_side: Option<f32>,
    btn_w: f32,
    gap: f32,
    sep_w: f32,
) -> f32 {
    comp_egui_kit::measure_fixed_slots_width(slots, overflow_button_side, btn_w, gap, sep_w)
}

/// Keep Settings and overflow reachable on narrow windows with oversized action buttons.
fn menu_button_side(row_width: f32, button_side: f32) -> f32 {
    let available_side = (row_width - button_side - 16.0) * 0.5;
    button_side.min(available_side.max(f32::from(ToolbarIconSize::DEFAULT_PT)))
}

#[cfg(test)]
pub fn resolve_toolbar_overflow_count(
    row_width: f32,
    quick_cfg: &ViewerQuickActionConfig,
) -> Vec<ToolbarAction> {
    resolve_toolbar_overflow_count_with(row_width, quick_cfg, ToolbarMetrics::default())
}

#[cfg(test)]
pub fn resolve_toolbar_overflow_count_with(
    row_width: f32,
    quick_cfg: &ViewerQuickActionConfig,
    metrics: ToolbarMetrics,
) -> Vec<ToolbarAction> {
    resolve_toolbar_overflow_tokens_with(row_width, quick_cfg, &[], metrics)
        .into_iter()
        .filter_map(|t| match t {
            TopBarToken::Builtin(act) => Some(act),
            TopBarToken::Plugin(_) => None,
        })
        .collect()
}

fn resolve_toolbar_overflow_tokens_with(
    row_width: f32,
    quick_cfg: &ViewerQuickActionConfig,
    plugin_items: &[PluginToolbarItem],
    metrics: ToolbarMetrics,
) -> Vec<TopBarToken> {
    let btn_w = metrics.button_side;
    let menu_side = menu_button_side(row_width, btn_w);
    let entries = to_toolbar_entries(quick_cfg, plugin_items);
    let mut demotion: Vec<TopBarToken> = DEMOTION_ORDER
        .iter()
        .copied()
        .map(TopBarToken::Builtin)
        .collect();
    for idx in 0..plugin_items.len() {
        demotion.push(TopBarToken::Plugin(idx));
    }
    comp_egui_kit::resolve_overflow_with_priority(
        row_width,
        menu_side,
        8.0,
        &entries,
        &demotion,
        |tok| match tok {
            TopBarToken::Builtin(act) => {
                act != ToolbarAction::Settings && is_quick_action_visible(act, quick_cfg)
            }
            TopBarToken::Plugin(idx) => plugin_items.get(idx).is_some_and(|item| {
                item.default_visible
                    || quick_cfg.contains_slot(&ViewerQuickSlot::Plugin(item.slot_token.clone()))
            }),
        },
        |tok| match tok {
            TopBarToken::Builtin(act) => {
                action_to_quick_id(act).is_some_and(|qid| quick_cfg.is_effectively_pinned(qid))
            }
            TopBarToken::Plugin(idx) => plugin_items.get(idx).is_some_and(|item| {
                quick_cfg
                    .is_slot_effectively_pinned(&ViewerQuickSlot::Plugin(item.slot_token.clone()))
            }),
        },
        menu_side,
        btn_w,
        metrics.gap,
        metrics.sep_w,
    )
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
        ToolbarAction::Info => ActionMeta {
            semantic_id: "btn-info",
            label: "Info",
            shortcut: "I",
            icon: Icon::Info,
            active: prefs.show_info,
            enabled: true,
            value: None,
        },
        ToolbarAction::Inspector => ActionMeta {
            semantic_id: "btn-inspector",
            label: "Inspector",
            shortcut: "N",
            icon: Icon::Search,
            active: prefs.show_inspector,
            enabled: true,
            value: None,
        },
        ToolbarAction::QuickEdit => ActionMeta {
            semantic_id: "btn-quick-edit",
            label: "Quick Edit Panel",
            shortcut: "Q",
            icon: Icon::Crop,
            active: prefs.show_quick_edit_panel,
            enabled: !dialog_open && state.current_path.is_some(),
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
        ToolbarAction::Print => ActionMeta {
            semantic_id: "btn-print",
            label: "Print Image",
            shortcut: "Ctrl+P",
            icon: Icon::Print,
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
        ToolbarAction::Info => intents.push(ViewerUiIntent::ToggleInfo),
        ToolbarAction::Inspector => intents.push(ViewerUiIntent::ToggleInspector),
        ToolbarAction::QuickEdit => intents.push(ViewerUiIntent::ToggleQuickEditPanel),
        ToolbarAction::Edit => intents.push(ViewerUiIntent::EditImageRequested),
        ToolbarAction::Print => intents.push(ViewerUiIntent::OpenPrintDialog),
        ToolbarAction::BackToManager => intents.push(ViewerUiIntent::BackToManagerRequested),
        ToolbarAction::Settings => intents.push(ViewerUiIntent::WorkspaceMenuClicked {
            anchor: anchor_pos,
            button_rect,
        }),
    }
}

fn emit_plugin_toolbar_intent(item: &PluginToolbarItem, intents: &mut Vec<ViewerUiIntent>) {
    if let Some(puid) = &item.target_panel_unique_id {
        intents.push(ViewerUiIntent::TogglePluginPanel(puid.clone()));
    } else if item.opens_settings {
        intents.push(ViewerUiIntent::OpenPluginSettings(Some(
            item.plugin_id.clone(),
        )));
    } else {
        intents.push(ViewerUiIntent::InvokePluginQuickAction {
            plugin_id: item.plugin_id.clone(),
            action_id: item.action_id.clone(),
            hook: item.hook.clone(),
            panel_id: item.panel_id.clone(),
        });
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
    button_side: f32,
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
        button_side.max(18.0),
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

/// Computed placement & viewport inset geometry for the Viewer toolbar in a single frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarZoneLayout {
    pub zone: Rect,
    pub fit_top_inset_pt: f32,
    pub fit_bottom_inset_pt: f32,
    pub edge_nav_top_inset_pt: f32,
    pub edge_nav_max_bottom_y: Option<f32>,
    pub bottom_chrome_base_pt: f32,
}

fn hud_desired_width(
    quick_cfg: &ViewerQuickActionConfig,
    plugin_items: &[PluginToolbarItem],
    metrics: ToolbarMetrics,
    max_w: f32,
    info_chip_w: f32,
) -> f32 {
    let menu_side = menu_button_side(max_w, metrics.button_side);
    let visible_settings_count = RIGHT_SETTINGS_GROUP
        .iter()
        .copied()
        .filter(|a| is_quick_action_visible(*a, quick_cfg))
        .count();
    let settings_w = group_width(visible_settings_count, menu_side, metrics.gap);
    let settings_gap = if settings_w > 0.0 || info_chip_w > 0.0 {
        8.0
    } else {
        0.0
    };
    let chip_pad = if info_chip_w > 0.0 && settings_w > 0.0 {
        info_chip_w + 6.0
    } else {
        info_chip_w
    };
    let slots = ordered_toolbar_slots_with_plugins(quick_cfg, plugin_items, &[]);
    let strip_w = fixed_slot_width(
        &slots,
        None,
        metrics.button_side,
        metrics.gap,
        metrics.sep_w,
    );
    let ideal_w = metrics.h_pad * 2.0 + strip_w + settings_gap + chip_pad + settings_w + 6.0;
    ideal_w.clamp((menu_side + metrics.h_pad * 2.0 + 32.0).min(max_w), max_w)
}

/// Resolve the Viewer toolbar screen [`Rect`] plus canvas fit & edge-nav insets without overlapping
/// docked sidebars, status bar, filmstrip, or edge-nav rails.
#[allow(clippy::too_many_arguments)]
pub fn compute_toolbar_zone(
    screen_rect: Rect,
    metrics: ToolbarMetrics,
    toolbar_cfg: &ToolbarConfig,
    quick_cfg: &ViewerQuickActionConfig,
    plugin_items: &[PluginToolbarItem],
    right_dock_left_x: Option<f32>,
    overlay_filmstrip_top_y: Option<f32>,
    docked_filmstrip_h_pt: f32,
    edge_nav_visible: bool,
    hud_info_chip: Option<&str>,
) -> ToolbarZoneLayout {
    let status_h = DesignTokens::STATUSBAR_HEIGHT;
    let right_limit = right_dock_left_x
        .map(|x| x.min(screen_rect.right()))
        .unwrap_or(screen_rect.right());
    let span_w = (right_limit - screen_rect.left()).max(80.0);

    match toolbar_cfg.placement {
        ToolbarPlacement::Top => {
            let zone = Rect::from_min_max(
                screen_rect.left_top(),
                Pos2::new(screen_rect.right(), screen_rect.top() + metrics.bar_height),
            );
            ToolbarZoneLayout {
                zone,
                fit_top_inset_pt: metrics.bar_height,
                fit_bottom_inset_pt: docked_filmstrip_h_pt + status_h,
                edge_nav_top_inset_pt: metrics.bar_height,
                edge_nav_max_bottom_y: None,
                bottom_chrome_base_pt: status_h,
            }
        }
        ToolbarPlacement::Bottom => {
            let bottom_chrome = status_h + metrics.bar_height;
            let bar_bottom = (screen_rect.bottom() - status_h).max(screen_rect.top() + 1.0);
            let bar_top = (bar_bottom - metrics.bar_height).max(screen_rect.top());
            let zone = Rect::from_min_max(
                Pos2::new(screen_rect.left(), bar_top),
                Pos2::new(screen_rect.right(), bar_bottom),
            );
            ToolbarZoneLayout {
                zone,
                fit_top_inset_pt: 0.0,
                fit_bottom_inset_pt: docked_filmstrip_h_pt + bottom_chrome,
                edge_nav_top_inset_pt: 0.0,
                edge_nav_max_bottom_y: None,
                bottom_chrome_base_pt: bottom_chrome,
            }
        }
        ToolbarPlacement::Hud => {
            let safe_margin = 12.0;
            let top_reserve = if edge_nav_visible && toolbar_cfg.hud_anchor.is_top() {
                32.0
            } else {
                safe_margin
            };
            let overlay_top_clearance = overlay_filmstrip_top_y
                .map(|y| (screen_rect.bottom() - y + 8.0).max(0.0))
                .unwrap_or(0.0);
            let bottom_clearance = (status_h + docked_filmstrip_h_pt + safe_margin)
                .max(overlay_top_clearance + safe_margin);
            let avail_w = (span_w - safe_margin * 2.0).max(48.0);
            let chip_w = if let Some(chip) = hud_info_chip {
                (chip.chars().count() as f32 * 6.4 + 12.0).min(200.0)
            } else {
                0.0
            };
            let pill_w = hud_desired_width(quick_cfg, plugin_items, metrics, avail_w, chip_w);
            let pill_h = metrics.bar_height;

            let min_x = screen_rect.left() + safe_margin;
            let max_x = (right_limit - safe_margin - pill_w).max(min_x);
            let x = match toolbar_cfg.hud_anchor {
                HudAnchor::TopLeft | HudAnchor::BottomLeft => min_x,
                HudAnchor::TopCenter | HudAnchor::BottomCenter => {
                    (screen_rect.left() + (span_w - pill_w) * 0.5).clamp(min_x, max_x)
                }
                HudAnchor::TopRight | HudAnchor::BottomRight => max_x,
            };
            let y = if toolbar_cfg.hud_anchor.is_top() {
                (screen_rect.top() + top_reserve)
                    .min((screen_rect.bottom() - bottom_clearance - pill_h).max(screen_rect.top()))
            } else {
                (screen_rect.bottom() - bottom_clearance - pill_h).max(screen_rect.top() + 8.0)
            };
            let zone = Rect::from_min_size(Pos2::new(x, y), egui::vec2(pill_w, pill_h));
            ToolbarZoneLayout {
                zone,
                fit_top_inset_pt: 0.0,
                fit_bottom_inset_pt: docked_filmstrip_h_pt + status_h,
                edge_nav_top_inset_pt: 0.0,
                edge_nav_max_bottom_y: if !toolbar_cfg.hud_anchor.is_top() {
                    Some((zone.top() - 8.0).max(screen_rect.top() + 36.0))
                } else {
                    None
                },
                bottom_chrome_base_pt: status_h,
            }
        }
    }
}

/// Whether the pointer sits near the anchored HUD zone (inside its padded band or flush edge),
/// ensuring zero polling when the HUD is hidden (`HudVisibility::AutoHide`).
pub fn hud_pointer_near_anchor(
    ptr: Option<Pos2>,
    screen_rect: Rect,
    hud_zone: Rect,
    anchor: HudAnchor,
    bar_height: f32,
) -> bool {
    let Some(p) = ptr else {
        return false;
    };
    if hud_zone.expand(18.0).contains(p) {
        return true;
    }
    let edge_band = (bar_height + 16.0).max(48.0);
    if anchor.is_top() {
        p.y <= screen_rect.top() + edge_band
            && p.x >= hud_zone.left() - 36.0
            && p.x <= hud_zone.right() + 36.0
    } else {
        p.y >= hud_zone.top() - 18.0
            && p.y <= (hud_zone.bottom() + 28.0).min(screen_rect.bottom())
            && p.x >= hud_zone.left() - 36.0
            && p.x <= hud_zone.right() + 36.0
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_top_bar(
    ui: &mut Ui,
    state: &ViewerState,
    prefs: &ViewerUiPrefs,
    quick_cfg: &ViewerQuickActionConfig,
    plugin_items: &[PluginToolbarItem],
    show_color_panel: bool,
    reader_options_open: bool,
    workspace_menu_open: bool,
    is_fullscreen: bool,
    dialog_open: bool,
    effective_pixel_scale: f32,
    metrics: ToolbarMetrics,
    zone: Rect,
    visible: bool,
    hud_info_chip: Option<&str>,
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
    let is_hud = prefs.toolbar.placement == ToolbarPlacement::Hud;
    let frame = if is_hud {
        Frame::NONE
            .fill(pal.bg_elevated.gamma_multiply(0.95))
            .inner_margin(Margin::symmetric(metrics.h_pad as i8, metrics.v_pad as i8))
            .corner_radius(CornerRadius::same(12))
            .stroke(Stroke::new(1.0, pal.border_strong))
    } else {
        Frame::NONE
            .fill(pal.bg_surface.gamma_multiply(0.97))
            .inner_margin(Margin::symmetric(metrics.h_pad as i8, metrics.v_pad as i8))
            .stroke(Stroke::new(1.0, pal.border))
    };

    let mut overflow_anchor: Option<Pos2> = None;
    let mut overflow_trigger_rect: Option<Rect> = None;
    let mut hidden_tokens: Vec<TopBarToken> = Vec::new();

    let area_resp = egui::Area::new(Id::unique("viewer_toolbar"))
        .order(Order::Middle)
        .fixed_pos(zone.min)
        .constrain(false)
        .movable(false)
        .show(&ctx, |ui| {
            frame.show(ui, |ui| {
                let inner_w = (zone.width() - metrics.h_pad * 2.0).max(1.0);
                let inner_h = (zone.height() - metrics.v_pad * 2.0).max(1.0);
                ui.set_min_size(egui::vec2(inner_w, inner_h));
                ui.set_max_size(egui::vec2(inner_w, inner_h));
                let row_rect = ui.available_rect_before_wrap();
                let menu_side = menu_button_side(row_rect.width(), metrics.button_side);

                let chip_label = hud_info_chip.filter(|s| !s.is_empty());
                let chip_w = chip_label
                    .map(|s| {
                        let est = (s.chars().count() as f32 * 6.4 + 12.0).clamp(54.0, 172.0);
                        est.min((row_rect.width() * 0.28).max(48.0))
                    })
                    .unwrap_or(0.0);
                let chip_reserve = if chip_w > 0.0 { chip_w + 6.0 } else { 0.0 };

                hidden_tokens = resolve_toolbar_overflow_tokens_with(
                    (row_rect.width() - chip_reserve).max(1.0),
                    quick_cfg,
                    plugin_items,
                    metrics,
                );
                let is_builtin_visible = |act: ToolbarAction| {
                    is_quick_action_visible(act, quick_cfg)
                        && !hidden_tokens.contains(&TopBarToken::Builtin(act))
                };

                if hidden_tokens.is_empty() {
                    *overflow_open = false;
                }

                ui.add_enabled_ui(!dialog_open, |ui| {
                    ui.spacing_mut().item_spacing.x = metrics.gap;

                    // Settings always occupies the far-right edge; everything else flows left to
                    // right through the user's ordered slots, with springs absorbing the slack.
                    let visible_settings: Vec<ToolbarAction> = RIGHT_SETTINGS_GROUP
                        .iter()
                        .copied()
                        .filter(|a| is_builtin_visible(*a))
                        .collect();
                    let settings_w = group_width(visible_settings.len(), menu_side, metrics.gap);
                    let tail_w = settings_w
                        + if chip_w > 0.0 {
                            chip_w + if settings_w > 0.0 { 6.0 } else { 0.0 }
                        } else {
                            0.0
                        };
                    let settings_gap = if tail_w > 0.0 { 8.0 } else { 0.0 };

                    let slots =
                        ordered_toolbar_slots_with_plugins(quick_cfg, plugin_items, &hidden_tokens);
                    let has_overflow = !hidden_tokens.is_empty();
                    let strip_w = fixed_slot_width(
                        &slots,
                        has_overflow.then_some(menu_side),
                        metrics.button_side,
                        metrics.gap,
                        metrics.sep_w,
                    );
                    let strip_rect = Rect::from_min_max(
                        row_rect.left_top(),
                        Pos2::new(
                            (row_rect.right() - tail_w - settings_gap).max(row_rect.left()),
                            row_rect.bottom(),
                        ),
                    );
                    let spring_w = comp_egui_kit::distribute_spring_width_with_gap(
                        strip_rect.width(),
                        strip_w,
                        metrics.gap,
                        &slots,
                        has_overflow,
                    );

                    ui.scope_builder(UiBuilder::new().max_rect(strip_rect), |ui| {
                        ui.horizontal_centered(|ui| {
                            let mut need_sep = false;
                            let mut last_was_spring = false;
                            let slot_count = slots.len();
                            for (idx, slot) in slots.iter().enumerate() {
                                match slot {
                                    ToolbarSlot::Spring => {
                                        let w = if idx + 1 == slot_count { 0.0 } else { spring_w };
                                        if w > 0.5 {
                                            ui.allocate_exact_size(
                                                egui::vec2(w, metrics.button_side),
                                                Sense::hover(),
                                            );
                                        }
                                        need_sep = false;
                                        last_was_spring = true;
                                    }
                                    ToolbarSlot::Group(tokens) if !tokens.is_empty() => {
                                        if need_sep {
                                            toolbar_separator_sized(
                                                ui,
                                                metrics.sep_w,
                                                metrics.sep_h,
                                            );
                                        }
                                        for &tok in tokens {
                                            match tok {
                                                TopBarToken::Builtin(act) => {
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
                                                        metrics.button_side,
                                                        semantics,
                                                        intents,
                                                    );
                                                }
                                                TopBarToken::Plugin(pidx) => {
                                                    if let Some(item) = plugin_items.get(pidx) {
                                                        let tooltip = if item.shortcut.is_empty() {
                                                            item.label.clone()
                                                        } else {
                                                            format!(
                                                                "{} ({})",
                                                                item.label, item.shortcut
                                                            )
                                                        };
                                                        let sem_id =
                                                            format!("btn-{}", item.unique_id);
                                                        let resp = toolbar_icon_button(
                                                            ui,
                                                            item.icon,
                                                            item.active,
                                                            item.enabled && !dialog_open,
                                                            &tooltip,
                                                            metrics.button_side.max(18.0),
                                                        );
                                                        semantics.record_response(
                                                            &sem_id,
                                                            "button",
                                                            &item.label,
                                                            &resp,
                                                            item.active,
                                                            None,
                                                        );
                                                        if resp.clicked() {
                                                            emit_plugin_toolbar_intent(
                                                                item, intents,
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        need_sep = true;
                                        last_was_spring = false;
                                    }
                                    ToolbarSlot::Group(_) => {}
                                }
                            }
                            if has_overflow {
                                if need_sep && !last_was_spring {
                                    toolbar_separator_sized(ui, metrics.sep_w, metrics.sep_h);
                                }
                                let more_r = toolbar_icon_button(
                                    ui,
                                    Icon::MoreHorizontal,
                                    *overflow_open,
                                    !dialog_open,
                                    "More Toolbar Controls",
                                    menu_side,
                                );
                                semantics.record_response(
                                    "btn-overflow",
                                    "button",
                                    "More Toolbar Controls",
                                    &more_r,
                                    *overflow_open,
                                    Some(format!("{}", hidden_tokens.len())),
                                );
                                if more_r.clicked() {
                                    *overflow_open = !*overflow_open;
                                }
                                overflow_trigger_rect = Some(more_r.rect);
                                overflow_anchor =
                                    Some(Pos2::new(more_r.rect.left(), more_r.rect.bottom() + 4.0));
                            }
                        });
                    });

                    if !visible_settings.is_empty() || chip_label.is_some() {
                        let tail_rect = Rect::from_min_max(
                            Pos2::new(row_rect.right() - tail_w, row_rect.top()),
                            row_rect.right_bottom(),
                        );
                        ui.scope_builder(UiBuilder::new().max_rect(tail_rect), |ui| {
                            ui.horizontal_centered(|ui| {
                                if let Some(text) = chip_label {
                                    comp_egui_kit::truncated_label(
                                        ui,
                                        egui::RichText::new(text)
                                            .size(DesignTokens::TEXT_CAPTION)
                                            .color(pal.text_muted),
                                        chip_w,
                                    );
                                    ui.add_space(6.0);
                                }
                                for act in &visible_settings {
                                    render_toolbar_btn(
                                        ui,
                                        *act,
                                        state,
                                        prefs,
                                        show_color_panel,
                                        reader_options_open,
                                        workspace_menu_open,
                                        is_fullscreen,
                                        dialog_open,
                                        effective_pixel_scale,
                                        menu_side,
                                        semantics,
                                        intents,
                                    );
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
        && !hidden_tokens.is_empty()
    {
        let mut entries: Vec<OwnedPopupMenuEntry> = Vec::with_capacity(hidden_tokens.len());
        let mut click_targets: Vec<(String, TopBarToken)> = Vec::with_capacity(hidden_tokens.len());
        for &tok in &hidden_tokens {
            match tok {
                TopBarToken::Builtin(act) => {
                    let m = describe_action(
                        act,
                        state,
                        prefs,
                        show_color_panel,
                        reader_options_open,
                        workspace_menu_open,
                        is_fullscreen,
                        dialog_open,
                    );
                    let mut item = OwnedPopupMenuItem::new(m.semantic_id, m.label)
                        .with_shortcut(m.shortcut)
                        .with_enabled(m.enabled)
                        .with_active(m.active);
                    item.icon = Some(m.icon);
                    entries.push(OwnedPopupMenuEntry::item(item));
                    click_targets.push((m.semantic_id.to_owned(), tok));
                }
                TopBarToken::Plugin(pidx) => {
                    if let Some(p) = plugin_items.get(pidx) {
                        let sem_id = format!("btn-{}", p.unique_id);
                        let mut item = OwnedPopupMenuItem::new(sem_id.clone(), &p.label)
                            .with_shortcut(&p.shortcut)
                            .with_enabled(p.enabled && !dialog_open)
                            .with_active(p.active);
                        item.icon = Some(p.icon);
                        entries.push(OwnedPopupMenuEntry::item(item));
                        click_targets.push((sem_id, tok));
                    }
                }
            }
        }
        let ov_out = owned_popup_menu_with_options(
            &ctx,
            "toolbar_overflow",
            anchor,
            &entries,
            overflow_open,
            PopupMenuOptions {
                trigger_rect: overflow_trigger_rect,
                trailing_check: true,
                stay_open_ids: &[],
            },
        );
        if let Some(clicked_id) = ov_out.clicked_id
            && let Some((_, tok)) = click_targets.into_iter().find(|(id, _)| id == &clicked_id)
        {
            match tok {
                TopBarToken::Builtin(act) => {
                    let trig_r = overflow_trigger_rect
                        .unwrap_or(Rect::from_min_size(anchor, egui::Vec2::ZERO));
                    emit_intent(act, state, effective_pixel_scale, trig_r, intents);
                }
                TopBarToken::Plugin(pidx) => {
                    if let Some(p) = plugin_items.get(pidx) {
                        emit_plugin_toolbar_intent(p, intents);
                    }
                }
            }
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
        value: Some(format!("overflow={}", hidden_tokens.len())),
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
        cfg.pinned.push(ViewerQuickActionId::Inspector.into());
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
    fn ordered_slots_follow_quick_action_order_with_springs_and_separators() {
        let cfg = ViewerQuickActionConfig {
            active: vec![
                ViewerQuickActionId::OpenFile.into(),
                ViewerQuickActionId::OpenFolder.into(),
                ViewerQuickActionId::Separator.into(),
                ViewerQuickActionId::Inspector.into(),
                ViewerQuickActionId::Spring.into(),
                ViewerQuickActionId::Refresh.into(),
                ViewerQuickActionId::BackToManager.into(),
            ],
            pinned: vec![ViewerQuickActionId::BackToManager.into()],
            ..ViewerQuickActionConfig::default()
        };
        assert!(!is_quick_action_visible(ToolbarAction::Prev, &cfg));
        assert!(!is_quick_action_visible(ToolbarAction::Fullscreen, &cfg));
        assert!(!is_quick_action_visible(ToolbarAction::Next, &cfg));
        assert!(!is_quick_action_visible(ToolbarAction::ViewSingle, &cfg));

        let slots = ordered_toolbar_slots(&cfg, &[]);
        assert_eq!(
            slots,
            vec![
                ToolbarSlot::Group(vec![ToolbarAction::Open, ToolbarAction::OpenFolder]),
                ToolbarSlot::Group(vec![ToolbarAction::Inspector]),
                ToolbarSlot::Spring,
                ToolbarSlot::Group(vec![ToolbarAction::Refresh, ToolbarAction::BackToManager]),
            ]
        );

        // Hidden actions are dropped from their group but keep the spring in place.
        let hidden = [ToolbarAction::Refresh];
        let slots = ordered_toolbar_slots(&cfg, &hidden);
        assert_eq!(
            slots.last(),
            Some(&ToolbarSlot::Group(vec![ToolbarAction::BackToManager]))
        );
        assert_eq!(
            slots
                .iter()
                .filter(|slot| matches!(slot, ToolbarSlot::Spring))
                .count(),
            1
        );
    }

    #[test]
    fn view_mode_group_is_one_slot_with_the_four_reader_buttons_in_order() {
        let cfg = ViewerQuickActionConfig {
            active: vec![ViewerQuickActionId::ViewModeGroup.into()],
            ..ViewerQuickActionConfig::default()
        };
        let slots = ordered_toolbar_slots(&cfg, &[]);
        assert_eq!(
            slots,
            vec![ToolbarSlot::Group(vec![
                ToolbarAction::ViewSingle,
                ToolbarAction::ViewManhwa,
                ToolbarAction::ViewDual,
                ToolbarAction::ReaderOptions,
            ])]
        );
        for act in [
            ToolbarAction::ViewSingle,
            ToolbarAction::ViewManhwa,
            ToolbarAction::ViewDual,
            ToolbarAction::ReaderOptions,
        ] {
            assert_eq!(
                action_enclosing_group(act),
                Some(ViewerQuickActionId::ViewModeGroup)
            );
        }
    }

    #[test]
    fn fixed_slot_width_ignores_springs_and_does_not_separate_across_them() {
        let slots = vec![
            ToolbarSlot::Group(vec![ToolbarAction::Refresh]),
            ToolbarSlot::Spring,
            ToolbarSlot::Group(vec![ToolbarAction::Inspector]),
        ];
        // Two runs of one button separated by a spring: the inter-run spring gap is not part of
        // the fixed width (it is the flexible slack itself).
        let w = fixed_slot_width(&slots, None, 24.0, 2.0, 4.0);
        assert_eq!(w, 24.0 + 24.0);
        // The overflow button joins the final run and gets one separator before it.
        let with_overflow = fixed_slot_width(&slots, Some(24.0), 24.0, 2.0, 4.0);
        assert_eq!(with_overflow, 24.0 + 24.0 + (2.0 + 4.0 + 2.0) + 24.0);

        let same_run = vec![
            ToolbarSlot::Group(vec![ToolbarAction::Refresh]),
            ToolbarSlot::Group(vec![ToolbarAction::Inspector]),
        ];
        assert_eq!(
            fixed_slot_width(&same_run, None, 24.0, 2.0, 4.0),
            group_width(2, 24.0, 2.0) + (2.0 + 4.0 + 2.0)
        );
    }

    #[test]
    fn leading_spring_and_spring_after_first_separator_survive_slot_resolution() {
        let leading_cfg = ViewerQuickActionConfig {
            active: vec![
                ViewerQuickActionId::Spring.into(),
                ViewerQuickActionId::Refresh.into(),
                ViewerQuickActionId::BackToManager.into(),
            ],
            ..ViewerQuickActionConfig::default()
        }
        .sanitized();
        assert_eq!(
            ordered_toolbar_slots(&leading_cfg, &[]),
            vec![
                ToolbarSlot::Spring,
                ToolbarSlot::Group(vec![ToolbarAction::Refresh, ToolbarAction::BackToManager]),
            ]
        );

        let after_sep_cfg = ViewerQuickActionConfig {
            active: vec![
                ViewerQuickActionId::Separator.into(),
                ViewerQuickActionId::Spring.into(),
                ViewerQuickActionId::Refresh.into(),
            ],
            ..ViewerQuickActionConfig::default()
        }
        .sanitized();
        assert_eq!(
            ordered_toolbar_slots(&after_sep_cfg, &[]),
            vec![
                ToolbarSlot::Spring,
                ToolbarSlot::Group(vec![ToolbarAction::Refresh]),
            ]
        );
    }

    #[test]
    fn larger_buttons_grow_the_bar_and_overflow_sooner() {
        let cfg = ViewerQuickActionConfig::default();
        let compact = ToolbarMetrics::from_icon_size(ToolbarIconSize::new(20));
        let xlarge = ToolbarMetrics::from_icon_size(ToolbarIconSize::new(32));
        assert_eq!(compact.button_side, 20.0);
        assert_eq!(xlarge.button_side, 32.0);
        assert_eq!(compact.bar_height, DesignTokens::TOOLBAR_HEIGHT);
        assert!(xlarge.bar_height > DesignTokens::TOOLBAR_HEIGHT);
        let w = 520.0;
        assert!(
            resolve_toolbar_overflow_count_with(w, &cfg, compact).len()
                <= resolve_toolbar_overflow_count_with(w, &cfg, xlarge).len()
        );
    }

    #[test]
    fn hud_zone_never_collides_with_filmstrip_status_sidebar_or_edge_nav() {
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let quick = ViewerQuickActionConfig::default();
        let filmstrip_top = Some(800.0 - DesignTokens::STATUSBAR_HEIGHT - 96.0);
        let sidebar_left = Some(980.0);

        for px in [20, 24, 28, 32] {
            let metrics = ToolbarMetrics::from_icon_size(ToolbarIconSize::new(px));
            for &placement in &ToolbarPlacement::ALL {
                for &anchor in &HudAnchor::ALL {
                    let tb = ToolbarConfig {
                        placement,
                        hud_anchor: anchor,
                        hud_visibility: viewer_protocol::HudVisibility::Always,
                        hud_auto_hide_ms: 900,
                        hud_show_info_chip: true,
                    };
                    let layout = compute_toolbar_zone(
                        screen,
                        metrics,
                        &tb,
                        &quick,
                        &[],
                        sidebar_left,
                        filmstrip_top,
                        0.0,
                        true,
                        Some("page.png · 100%"),
                    );
                    assert!(
                        layout.zone.bottom() <= 800.0 - DesignTokens::STATUSBAR_HEIGHT + 0.1,
                        "toolbar bottom overlaps status bar: {:?}",
                        layout.zone
                    );
                    if placement == ToolbarPlacement::Hud {
                        if let Some(ft) = filmstrip_top {
                            assert!(
                                layout.zone.bottom() <= ft + 0.1,
                                "HUD overlaps overlay filmstrip: {:?}",
                                layout.zone
                            );
                        }
                        if let Some(sb) = sidebar_left {
                            assert!(
                                layout.zone.right() <= sb,
                                "HUD overlaps sidebar: {:?}",
                                layout.zone
                            );
                        }
                    }
                }
            }
        }
    }
}
