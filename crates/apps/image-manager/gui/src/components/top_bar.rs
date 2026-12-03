//! App-local Manager Menu Bar + Quick Actions Bar matching classic Photon layout:
//! - Left: hover-switchable desktop Menu Bar (`File  Edit  View  Window  Help`) + vertical
//!   divider + Quick Actions (`Copy  Paste | Rename  Trash | Refresh`) with graceful narrow overflow
//! - Far right: `Fullscreen` & `Settings` (`Ctrl+,`).

use comp_dir_scan::browser::{ThumbSize, step_thumb_size};
use comp_egui_kit::{
    Icon, MenubarItemSpec, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, SegmentOption,
    ThemeMode, ToolbarEntry, ToolbarSlot, active_palette, build_toolbar_slots,
    distribute_spring_width_with_gap, measure_fixed_slots_width, menubar_row,
    popup_menu_with_options, resolve_overflow_with_priority, toolbar_icon_button,
    toolbar_separator_sized,
};
use comp_egui_viewport::{SemanticCollector, ViewportSemanticNode};
use egui::{
    Align, Context, Frame, Id, Layout, Margin, Order, Pos2, Rect, Stroke, Ui, UiBuilder, Vec2,
};
use manager_protocol::{
    ManagerCommand, ManagerQuickActionConfig, ManagerQuickActionId, ManagerSortField,
    ManagerSortOrder, ManagerState, ManagerThumbSize, ManagerViewMode,
};

use super::{ManagerMenuKind, ManagerUiIntent};
use crate::ui_prefs::ManagerUiPrefs;

pub const TOOLBAR_BTN_SIZE: f32 = 24.0;
const TOOLBAR_GAP: f32 = 2.0;
const TOOLBAR_SEP_W: f32 = 6.0;
const TOOLBAR_SEP_H: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    OpenFolder,
    Copy,
    Paste,
    Rename,
    Trash,
    Refresh,
}

const MENU_SPECS: [(ManagerMenuKind, &str, &str); 6] = [
    (ManagerMenuKind::File, "menu-file", "File"),
    (ManagerMenuKind::Edit, "menu-edit", "Edit"),
    (ManagerMenuKind::View, "menu-view", "View"),
    (ManagerMenuKind::Actions, "menu-actions", "Actions"),
    (ManagerMenuKind::Window, "menu-window", "Window"),
    (ManagerMenuKind::Help, "menu-help", "Help"),
];

// Progressive overflow demotion when window shrinks ultra narrow (`OpenFolder` demoted last).
const QUICK_DEMOTION_ORDER: [QuickAction; 6] = [
    QuickAction::Refresh,
    QuickAction::Trash,
    QuickAction::Rename,
    QuickAction::Paste,
    QuickAction::Copy,
    QuickAction::OpenFolder,
];

fn to_scan_thumb(sz: ManagerThumbSize) -> ThumbSize {
    match sz {
        ManagerThumbSize::Xs => ThumbSize::Xs,
        ManagerThumbSize::S => ThumbSize::S,
        ManagerThumbSize::M => ThumbSize::M,
        ManagerThumbSize::L => ThumbSize::L,
        ManagerThumbSize::Xl => ThumbSize::Xl,
    }
}

pub(crate) fn from_scan_thumb(sz: ThumbSize) -> ManagerThumbSize {
    match sz {
        ThumbSize::Xs => ManagerThumbSize::Xs,
        ThumbSize::S => ManagerThumbSize::S,
        ThumbSize::M => ManagerThumbSize::M,
        ThumbSize::L => ManagerThumbSize::L,
        ThumbSize::Xl => ManagerThumbSize::Xl,
    }
}

fn quick_meta(act: QuickAction, state: &ManagerState) -> (Icon, &'static str, &'static str, bool) {
    let has_folder = state.current_folder.is_some();
    let has_sel = !state.selection.is_empty();
    let single_sel = state.selection.len() == 1;
    match act {
        QuickAction::OpenFolder => (
            Icon::FolderOpen,
            "btn-open-folder",
            "Open Folder (Ctrl+O)",
            true,
        ),
        QuickAction::Copy => (Icon::Copy, "btn-copy", "Copy (Ctrl+C)", has_sel),
        QuickAction::Paste => (Icon::Paste, "btn-paste", "Paste (Ctrl+V)", has_folder),
        QuickAction::Rename => (Icon::Rename, "btn-rename", "Rename (F2)", single_sel),
        QuickAction::Trash => (Icon::Trash, "btn-trash", "Move to Trash (Del)", has_sel),
        QuickAction::Refresh => (
            Icon::Refresh,
            "btn-refresh",
            "Refresh Folder (F5)",
            has_folder,
        ),
    }
}

fn quick_to_intent(act: QuickAction, state: &ManagerState, intents: &mut Vec<ManagerUiIntent>) {
    match act {
        QuickAction::OpenFolder => intents.push(ManagerUiIntent::OpenFolderDialogRequested),
        QuickAction::Copy => {
            if !state.selection.is_empty() {
                intents.push(ManagerUiIntent::CopyFilesRequested(state.selection.clone()));
            }
        }
        QuickAction::Paste => intents.push(ManagerUiIntent::PasteFilesRequested),
        QuickAction::Rename => {
            if let Some(first) = state
                .selection
                .first()
                .filter(|_| state.selection.len() == 1)
            {
                intents.push(ManagerUiIntent::StartRenameRequested(first.clone()));
            }
        }
        QuickAction::Trash => {
            if !state.selection.is_empty() {
                intents.push(ManagerUiIntent::TrashRequested(state.selection.clone()));
            }
        }
        QuickAction::Refresh => intents.push(ManagerUiIntent::Domain(ManagerCommand::Refresh)),
    }
}

fn to_quick_action(id: ManagerQuickActionId) -> Option<QuickAction> {
    match id {
        ManagerQuickActionId::Separator | ManagerQuickActionId::Spring => None,
        ManagerQuickActionId::OpenFolder => Some(QuickAction::OpenFolder),
        ManagerQuickActionId::Copy => Some(QuickAction::Copy),
        ManagerQuickActionId::Paste => Some(QuickAction::Paste),
        ManagerQuickActionId::Rename => Some(QuickAction::Rename),
        ManagerQuickActionId::Trash => Some(QuickAction::Trash),
        ManagerQuickActionId::Refresh => Some(QuickAction::Refresh),
    }
}

fn to_quick_id(act: QuickAction) -> ManagerQuickActionId {
    match act {
        QuickAction::OpenFolder => ManagerQuickActionId::OpenFolder,
        QuickAction::Copy => ManagerQuickActionId::Copy,
        QuickAction::Paste => ManagerQuickActionId::Paste,
        QuickAction::Rename => ManagerQuickActionId::Rename,
        QuickAction::Trash => ManagerQuickActionId::Trash,
        QuickAction::Refresh => ManagerQuickActionId::Refresh,
    }
}

fn to_toolbar_entries(cfg: &ManagerQuickActionConfig) -> Vec<ToolbarEntry<QuickAction>> {
    cfg.active
        .iter()
        .map(|&id| match id {
            ManagerQuickActionId::Separator => ToolbarEntry::Separator,
            ManagerQuickActionId::Spring => ToolbarEntry::Spring,
            _ => ToolbarEntry::Action(to_quick_action(id).expect("action variant")),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn render_top_bar_inner(
    ui: &mut Ui,
    state: &ManagerState,
    prefs: &ManagerUiPrefs,
    quick_cfg: &ManagerQuickActionConfig,
    active_menu: &mut Option<ManagerMenuKind>,
    overflow_open: &mut bool,
    semantics: &mut SemanticCollector,
    intents: &mut Vec<ManagerUiIntent>,
    menu_anchor: &mut Option<(Pos2, Rect)>,
    workspace_anchor: &mut Option<(Pos2, Rect)>,
    overflow_anchor: &mut Option<(Pos2, Rect)>,
    overflow_actions: &mut Vec<QuickAction>,
) {
    let row_w = ui.available_width().max(120.0);
    let row_h = 26.0;
    let (row_rect, _) = ui.allocate_exact_size(Vec2::new(row_w, row_h), egui::Sense::hover());
    let menu_est_w = 240.0_f32;
    let right_w = TOOLBAR_BTN_SIZE;

    let entries = to_toolbar_entries(quick_cfg);
    let active_actions: Vec<QuickAction> = quick_cfg
        .active
        .iter()
        .copied()
        .filter_map(to_quick_action)
        .collect();
    let avail_for_quick = (row_w - menu_est_w - right_w - 24.0).max(0.0);
    let hidden_vec = resolve_overflow_with_priority(
        avail_for_quick,
        0.0,
        TOOLBAR_SEP_W + TOOLBAR_GAP * 2.0,
        &entries,
        &QUICK_DEMOTION_ORDER,
        |act| active_actions.contains(&act),
        |act| quick_cfg.pinned.contains(&to_quick_id(act)),
        TOOLBAR_BTN_SIZE,
        TOOLBAR_BTN_SIZE,
        TOOLBAR_GAP,
        TOOLBAR_SEP_W,
    );
    *overflow_actions = hidden_vec.clone();
    if overflow_actions.is_empty() {
        *overflow_open = false;
    }

    // Left: Menu Bar + Vertical Divider + Quick Actions
    let left_rect = Rect::from_min_size(
        row_rect.min,
        Vec2::new((row_w - right_w - 8.0).max(80.0), row_h),
    );
    let mut left_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(left_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    {
        let ui = &mut left_ui;
        ui.spacing_mut().item_spacing.x = 4.0;
        let specs: Vec<MenubarItemSpec<'_>> = MENU_SPECS
            .iter()
            .map(|&(kind, id, label)| MenubarItemSpec {
                id,
                label,
                active: *active_menu == Some(kind),
            })
            .collect();
        let prev_menu = *active_menu;
        let mb = menubar_row(ui, &specs);
        for (idx, &(_, id, label)) in MENU_SPECS.iter().enumerate() {
            if let Some(rect) = mb.item_rects.get(idx).copied() {
                semantics.push(ViewportSemanticNode {
                    id: id.to_owned(),
                    role: "menuitem".to_owned(),
                    label: label.to_owned(),
                    rect: Some(rect),
                    enabled: true,
                    selected: *active_menu == Some(MENU_SPECS[idx].0),
                    visible: true,
                    value: None,
                });
            }
        }
        let bar_menu_open = MENU_SPECS.iter().any(|&(k, _, _)| prev_menu == Some(k));
        if let Some(c_idx) = mb.clicked_index {
            let target = MENU_SPECS[c_idx].0;
            *active_menu = if prev_menu == Some(target) {
                None
            } else {
                Some(target)
            };
        } else if bar_menu_open && let Some(h_idx) = mb.hovered_index {
            let target = MENU_SPECS[h_idx].0;
            if prev_menu != Some(target) {
                *active_menu = Some(target);
            }
        }
        if let Some(cur) = *active_menu
            && let Some(idx) = MENU_SPECS.iter().position(|&(k, _, _)| k == cur)
            && let Some(r) = mb.item_rects.get(idx)
        {
            *menu_anchor = Some((Pos2::new(r.left(), r.bottom() + 4.0), *r));
        }

        let slots = build_toolbar_slots(&entries, &hidden_vec);
        let has_overflow = !overflow_actions.is_empty();
        let remaining_w = (left_rect.right() - ui.cursor().left()).max(0.0);
        let first_sep_w = if slots.is_empty() && !has_overflow {
            0.0
        } else {
            TOOLBAR_SEP_W + TOOLBAR_GAP
        };
        let fixed_w = first_sep_w
            + measure_fixed_slots_width(
                &slots,
                has_overflow.then_some(TOOLBAR_BTN_SIZE),
                TOOLBAR_BTN_SIZE,
                TOOLBAR_GAP,
                TOOLBAR_SEP_W,
            );
        let spring_w = distribute_spring_width_with_gap(
            remaining_w,
            fixed_w,
            TOOLBAR_GAP,
            &slots,
            has_overflow,
        );

        ui.spacing_mut().item_spacing.x = TOOLBAR_GAP;
        let mut need_sep = false;
        let mut drew_initial_sep = false;
        for slot in &slots {
            match slot {
                ToolbarSlot::Spring => {
                    if !drew_initial_sep {
                        toolbar_separator_sized(ui, TOOLBAR_SEP_W, TOOLBAR_SEP_H);
                        drew_initial_sep = true;
                    }
                    if spring_w > 0.5 {
                        ui.allocate_exact_size(
                            Vec2::new(spring_w, TOOLBAR_BTN_SIZE),
                            egui::Sense::hover(),
                        );
                    }
                    need_sep = false;
                }
                ToolbarSlot::Group(grp) if !grp.is_empty() => {
                    if !drew_initial_sep || need_sep {
                        toolbar_separator_sized(ui, TOOLBAR_SEP_W, TOOLBAR_SEP_H);
                        drew_initial_sep = true;
                    }
                    for &act in grp {
                        let (ic, id, tip, enabled) = quick_meta(act, state);
                        let r = toolbar_icon_button(ui, ic, false, enabled, tip, TOOLBAR_BTN_SIZE);
                        if r.clicked() {
                            *active_menu = None;
                            quick_to_intent(act, state, intents);
                        }
                        semantics.record_response(id, "button", tip, &r, false, None);
                    }
                    need_sep = true;
                }
                ToolbarSlot::Group(_) => {}
            }
        }

        if !overflow_actions.is_empty() {
            if !drew_initial_sep || need_sep {
                toolbar_separator_sized(ui, TOOLBAR_SEP_W, TOOLBAR_SEP_H);
            }
            let ov_r = toolbar_icon_button(
                ui,
                Icon::MoreHorizontal,
                *overflow_open,
                true,
                "More Quick Actions",
                TOOLBAR_BTN_SIZE,
            );
            *overflow_anchor = Some((
                Pos2::new(ov_r.rect.left(), ov_r.rect.bottom() + 4.0),
                ov_r.rect,
            ));
            if ov_r.clicked() {
                *active_menu = None;
                *overflow_open = !*overflow_open;
            }
            semantics.record_response(
                "btn-toolbar-overflow",
                "button",
                "More Quick Actions",
                &ov_r,
                *overflow_open,
                None,
            );
        }
    }

    // Far Right: Workspace & Settings
    let right_rect = Rect::from_min_size(
        Pos2::new(row_rect.left() + row_w - right_w, row_rect.top()),
        Vec2::new(right_w, row_h),
    );
    let mut right_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(right_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    {
        let ui = &mut right_ui;
        ui.spacing_mut().item_spacing.x = TOOLBAR_GAP;
        let was_ws_open = *active_menu == Some(ManagerMenuKind::Workspace);
        let ws_active = was_ws_open || prefs.show_settings_dialog;
        let settings_r = toolbar_icon_button(
            ui,
            Icon::Settings,
            ws_active,
            true,
            "Appearance & Settings",
            TOOLBAR_BTN_SIZE,
        );
        *workspace_anchor = Some((
            Pos2::new(settings_r.rect.left(), settings_r.rect.bottom() + 4.0),
            settings_r.rect,
        ));
        if settings_r.clicked() {
            *overflow_open = false;
            *active_menu = if was_ws_open {
                None
            } else {
                Some(ManagerMenuKind::Workspace)
            };
        }
        semantics.record_response(
            "btn-settings",
            "button",
            "Appearance & Settings",
            &settings_r,
            ws_active,
            None,
        );
    }
}

/// Plugin item registered for Manager's top-level `Actions` menu.
#[derive(Debug, Clone)]
pub struct PluginActionsMenuEntry {
    pub id: String,
    pub label: String,
    pub icon: Option<Icon>,
    pub enabled: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn render_top_bar(
    ui: &mut Ui,
    ctx: &Context,
    state: &ManagerState,
    prefs: &ManagerUiPrefs,
    quick_cfg: &ManagerQuickActionConfig,
    plugin_actions: &[PluginActionsMenuEntry],
    filter_bar_open: bool,
    fullscreen: bool,
    active_menu: &mut Option<ManagerMenuKind>,
    overflow_open: &mut bool,
    sort_anchor: Option<(Pos2, Rect)>,
    semantics: &mut SemanticCollector,
) -> Vec<ManagerUiIntent> {
    let mut intents = Vec::new();
    let pal = active_palette(ctx);
    let mut menu_anchor: Option<(Pos2, Rect)> = None;
    let mut workspace_anchor: Option<(Pos2, Rect)> = None;
    let mut overflow_anchor: Option<(Pos2, Rect)> = None;
    let mut overflow_actions: Vec<QuickAction> = Vec::new();

    let prev_menu_before_bar = *active_menu;

    if !fullscreen {
        let panel_resp = egui::Panel::top("manager_top_bar")
            .frame(
                Frame::NONE
                    .fill(pal.bg_surface)
                    .inner_margin(Margin::symmetric(10, 5)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                render_top_bar_inner(
                    ui,
                    state,
                    prefs,
                    quick_cfg,
                    active_menu,
                    overflow_open,
                    semantics,
                    &mut intents,
                    &mut menu_anchor,
                    &mut workspace_anchor,
                    &mut overflow_anchor,
                    &mut overflow_actions,
                );
            });
        let r = panel_resp.response.rect;
        ui.painter().line_segment(
            [
                Pos2::new(r.left(), r.bottom()),
                Pos2::new(r.right(), r.bottom()),
            ],
            Stroke::new(1.0, pal.border.gamma_multiply(0.6)),
        );
    } else {
        let hover_near_top = ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y <= 46.0));
        let show = hover_near_top
            || (*active_menu).is_some_and(|m| {
                m != ManagerMenuKind::Sort && m != ManagerMenuKind::HeaderOverflow
            })
            || *overflow_open;
        if show {
            let content_rect = ctx.content_rect();
            let zone = Rect::from_min_size(content_rect.min, Vec2::new(content_rect.width(), 36.0));
            egui::Area::new(Id::unique("manager_top_bar_fs"))
                .order(Order::Middle)
                .fixed_pos(zone.min)
                .constrain(false)
                .movable(false)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(pal.bg_surface.gamma_multiply(0.96))
                        .inner_margin(Margin::symmetric(10, 5))
                        .stroke(Stroke::new(1.0, pal.border))
                        .show(ui, |ui| {
                            ui.set_min_width((zone.width() - 20.0).max(120.0));
                            render_top_bar_inner(
                                ui,
                                state,
                                prefs,
                                quick_cfg,
                                active_menu,
                                overflow_open,
                                semantics,
                                &mut intents,
                                &mut menu_anchor,
                                &mut workspace_anchor,
                                &mut overflow_anchor,
                                &mut overflow_actions,
                            );
                        });
                });
        }
    }

    // Active Menu Bar Popup (`File`, `Edit`, `View`, `Window`, `Help`)
    if let Some(kind) = *active_menu
        && !matches!(
            kind,
            ManagerMenuKind::Sort | ManagerMenuKind::HeaderOverflow | ManagerMenuKind::Workspace
        )
        && let Some((anchor, trig_rect)) = menu_anchor
    {
        let menu_triggered_in_bar = *active_menu != prev_menu_before_bar;
        let entries = build_menubar_popup_entries(
            kind,
            state,
            prefs,
            plugin_actions,
            filter_bar_open,
            fullscreen,
        );
        let mut open = true;
        let popup_id = format!("manager_menubar_popup_{kind:?}");
        let mb_out = popup_menu_with_options(
            ctx,
            &popup_id,
            anchor,
            &entries,
            &mut open,
            PopupMenuOptions {
                trigger_rect: Some(trig_rect),
                trailing_check: true,
                stay_open_ids: &[],
            },
        );
        for (id, rect) in &mb_out.item_rects {
            if let Some(PopupMenuEntry::Item(it)) = entries
                .iter()
                .find(|e| matches!(e, PopupMenuEntry::Item(it) if it.id == id))
            {
                semantics.push(ViewportSemanticNode {
                    id: id.clone(),
                    role: "menuitem".to_owned(),
                    label: it.label.to_owned(),
                    rect: Some(*rect),
                    enabled: it.enabled,
                    selected: it.active,
                    visible: true,
                    value: it.active.then(|| "checked".to_owned()),
                });
            }
        }
        if let Some(clicked_id) = mb_out.clicked_id {
            dispatch_menubar_popup_id(&clicked_id, state, &mut intents);
        }
        if !open && !menu_triggered_in_bar {
            *active_menu = None;
        }
    }

    // Sort Dropdown Menu (triggered from integrated manager header)
    if *active_menu == Some(ManagerMenuKind::Sort)
        && let Some((anchor, trig_rect)) = sort_anchor
    {
        let entries = [
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sort-name",
                label: "Name",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: state.sort_field == ManagerSortField::Name,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sort-modified",
                label: "Modified",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: state.sort_field == ManagerSortField::Modified,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sort-size",
                label: "Size",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: state.sort_field == ManagerSortField::Size,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sort-kind",
                label: "Type",
                shortcut: "",
                icon: None,
                enabled: true,
                danger: false,
                active: state.sort_field == ManagerSortField::Kind,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "order-asc",
                label: "Ascending",
                shortcut: "",
                icon: Some(Icon::SortAsc),
                enabled: true,
                danger: false,
                active: state.sort_order == ManagerSortOrder::Asc,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "order-desc",
                label: "Descending",
                shortcut: "",
                icon: Some(Icon::SortDesc),
                enabled: true,
                danger: false,
                active: state.sort_order == ManagerSortOrder::Desc,
            }),
        ];
        let mut open = true;
        let sort_out = popup_menu_with_options(
            ctx,
            "manager_sort_popup",
            anchor,
            &entries,
            &mut open,
            PopupMenuOptions {
                trigger_rect: Some(trig_rect),
                trailing_check: true,
                stay_open_ids: &[],
            },
        );
        if let Some(clicked_id) = sort_out.clicked_id {
            *active_menu = None;
            dispatch_sort_popup_id(&clicked_id, &mut intents);
        } else if !open {
            *active_menu = None;
        }
    }

    // Appearance & Settings Dropdown Menu (far right `Appearance & Settings` gear button)
    if *active_menu == Some(ManagerMenuKind::Workspace)
        && let Some((anchor, trig_rect)) = workspace_anchor
    {
        let menu_triggered_in_bar = *active_menu != prev_menu_before_bar;
        let theme_modes = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];
        let theme_segs = [
            SegmentOption {
                id: "ws-theme-dark",
                label: "Dark",
                icon: None,
                tooltip: "Switch to Dark theme",
            },
            SegmentOption {
                id: "ws-theme-light",
                label: "Light",
                icon: None,
                tooltip: "Switch to Light theme",
            },
            SegmentOption {
                id: "ws-theme-system",
                label: "System",
                icon: None,
                tooltip: "Follow OS theme",
            },
        ];
        let theme_sel = theme_modes
            .iter()
            .position(|&m| m == prefs.theme_mode)
            .unwrap_or(0);
        let ws_specs: [(&'static str, &'static str, &'static str, Icon, bool); 6] = [
            (
                "ws-panel-qa",
                "Quick Access",
                "",
                Icon::Star,
                prefs.show_quick_access,
            ),
            (
                "ws-panel-explorer",
                "Explorer",
                "",
                Icon::Folder,
                prefs.show_explorer,
            ),
            (
                "ws-panel-preview",
                "Preview",
                "",
                Icon::ImageFile,
                prefs.show_preview,
            ),
            (
                "ws-panel-info",
                "Info & Inspector",
                "",
                Icon::Info,
                prefs.show_info,
            ),
            ("ws-reset-layout", "Reset Layout", "", Icon::Refresh, false),
            (
                "ws-open-settings",
                "Settings…",
                "Ctrl+,",
                Icon::Settings,
                false,
            ),
        ];
        let ws_item = |idx: usize| {
            let (id, label, shortcut, icon, active) = ws_specs[idx];
            PopupMenuEntry::Item(PopupMenuItem {
                id,
                label,
                shortcut,
                icon: Some(icon),
                enabled: true,
                danger: false,
                active,
            })
        };
        let ws_more_tools = [
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ws-more-open-folder",
                label: "Open Folder…",
                shortcut: "Ctrl+O",
                icon: Some(Icon::FolderOpen),
                enabled: true,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ws-more-new-folder",
                label: "New Folder…",
                shortcut: "Ctrl+Shift+N",
                icon: Some(Icon::Folder),
                enabled: true,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ws-more-filter",
                label: "Filter Bar",
                shortcut: "Ctrl+F",
                icon: Some(Icon::Search),
                enabled: true,
                danger: false,
                active: filter_bar_open,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ws-more-thumbs",
                label: "Thumbnails",
                shortcut: "",
                icon: Some(Icon::ImageFile),
                enabled: true,
                danger: false,
                active: prefs.show_thumbnails,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ws-more-fullscreen",
                label: "Toggle Fullscreen",
                shortcut: "F11",
                icon: Some(Icon::Fullscreen),
                enabled: true,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "ws-more-shortcuts",
                label: "Keyboard Shortcuts…",
                shortcut: "?",
                icon: Some(Icon::Info),
                enabled: true,
                danger: false,
                active: false,
            }),
        ];
        let entries = [
            PopupMenuEntry::Segmented {
                items: &theme_segs,
                selected: theme_sel,
            },
            PopupMenuEntry::Separator,
            ws_item(0),
            ws_item(1),
            ws_item(2),
            ws_item(3),
            PopupMenuEntry::Separator,
            ws_item(4),
            PopupMenuEntry::Submenu {
                id: "ws-more-tools",
                label: "More Tools",
                icon: Some(Icon::Settings),
                enabled: true,
                items: &ws_more_tools,
            },
            PopupMenuEntry::Separator,
            ws_item(5),
        ];
        let mut open = true;
        let ws_out = popup_menu_with_options(
            ctx,
            "manager_workspace_popup",
            anchor,
            &entries,
            &mut open,
            PopupMenuOptions {
                trigger_rect: Some(trig_rect),
                trailing_check: true,
                stay_open_ids: &[],
            },
        );
        for (id, rect) in &ws_out.item_rects {
            if let Some(&(_, label, _, _, active)) = ws_specs.iter().find(|&&(sid, ..)| sid == id) {
                semantics.push(ViewportSemanticNode {
                    id: id.clone(),
                    role: "menuitem".to_owned(),
                    label: label.to_owned(),
                    rect: Some(*rect),
                    enabled: true,
                    selected: active,
                    visible: true,
                    value: None,
                });
            } else if let Some((s_idx, seg)) = theme_segs
                .iter()
                .enumerate()
                .find(|(_, s)| s.id == id.as_str())
            {
                semantics.push(ViewportSemanticNode {
                    id: id.clone(),
                    role: "menuitem".to_owned(),
                    label: seg.label.to_owned(),
                    rect: Some(*rect),
                    enabled: true,
                    selected: s_idx == theme_sel,
                    visible: true,
                    value: None,
                });
            }
        }
        if let Some(clicked_id) = ws_out.clicked_id {
            match clicked_id.as_str() {
                "ws-theme-dark" => intents.push(ManagerUiIntent::SetThemeMode(ThemeMode::Dark)),
                "ws-theme-light" => intents.push(ManagerUiIntent::SetThemeMode(ThemeMode::Light)),
                "ws-theme-system" => intents.push(ManagerUiIntent::SetThemeMode(ThemeMode::System)),
                "ws-panel-qa" => intents.push(ManagerUiIntent::ToggleQuickAccessPanel),
                "ws-panel-explorer" => intents.push(ManagerUiIntent::ToggleExplorerPanel),
                "ws-panel-preview" => intents.push(ManagerUiIntent::TogglePreviewPanel),
                "ws-panel-info" => intents.push(ManagerUiIntent::ToggleInfoPanel),
                "ws-reset-layout" => intents.push(ManagerUiIntent::ResetLayoutRequested),
                "ws-more-open-folder" => intents.push(ManagerUiIntent::OpenFolderDialogRequested),
                "ws-more-new-folder" => intents.push(ManagerUiIntent::StartNewFolderRequested),
                "ws-more-filter" => intents.push(ManagerUiIntent::ToggleFilterBar),
                "ws-more-thumbs" => intents.push(ManagerUiIntent::ToggleThumbnails),
                "ws-more-fullscreen" => intents.push(ManagerUiIntent::ToggleFullscreen),
                "ws-more-shortcuts" => intents.push(ManagerUiIntent::OpenShortcuts),
                "ws-open-settings" => intents.push(ManagerUiIntent::OpenSettings),
                _ => {}
            }
        }
        if !open && !menu_triggered_in_bar {
            *active_menu = None;
        }
    }

    // Progressive Overflow Popup (`...`)
    if *overflow_open && let Some((anchor, trig_rect)) = overflow_anchor {
        let mut items = Vec::with_capacity(overflow_actions.len());
        for &act in &overflow_actions {
            let (ic, id, tip, enabled) = quick_meta(act, state);
            items.push(PopupMenuEntry::Item(PopupMenuItem {
                id,
                label: tip,
                shortcut: "",
                icon: Some(ic),
                enabled,
                danger: false,
                active: false,
            }));
        }
        let mut open = *overflow_open;
        let ov_out = popup_menu_with_options(
            ctx,
            "manager_overflow_menu",
            anchor,
            &items,
            &mut open,
            PopupMenuOptions {
                trigger_rect: Some(trig_rect),
                trailing_check: false,
                stay_open_ids: &[],
            },
        );
        if let Some(clicked_id) = ov_out.clicked_id {
            *overflow_open = false;
            if let Some(&act) = overflow_actions
                .iter()
                .find(|&&a| quick_meta(a, state).1 == clicked_id)
            {
                quick_to_intent(act, state, &mut intents);
            }
        } else {
            *overflow_open = open;
        }
    }

    intents
}

fn build_menubar_popup_entries<'a>(
    kind: ManagerMenuKind,
    state: &ManagerState,
    prefs: &ManagerUiPrefs,
    plugin_actions: &'a [PluginActionsMenuEntry],
    filter_bar_open: bool,
    fullscreen: bool,
) -> Vec<PopupMenuEntry<'a>> {
    let has_folder = state.current_folder.is_some();
    let has_sel = !state.selection.is_empty();
    let single_sel = state.selection.len() == 1;
    let first_sel_entry = state
        .selection
        .first()
        .and_then(|p| state.entries.iter().find(|e| &e.path == p));
    let can_view_image = single_sel && first_sel_entry.is_some_and(|e| e.is_image);
    let can_open_ext = single_sel && first_sel_entry.is_some_and(|e| !e.is_dir);
    let scan_sz = to_scan_thumb(state.thumb_size);

    match kind {
        ManagerMenuKind::File => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-open-folder",
                label: "Open Folder…",
                shortcut: "Ctrl+O",
                icon: Some(Icon::FolderOpen),
                enabled: true,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-new-folder",
                label: "New Folder…",
                shortcut: "Ctrl+Shift+N",
                icon: Some(Icon::FolderPlus),
                enabled: has_folder,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-view-image",
                label: "Open in Image Viewer",
                shortcut: "Enter",
                icon: Some(Icon::Viewer),
                enabled: can_view_image,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-open-with",
                label: "Open With…",
                shortcut: "",
                icon: Some(Icon::ExternalOpen),
                enabled: can_open_ext,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-reveal",
                label: "Reveal in File Manager",
                shortcut: "",
                icon: Some(Icon::FolderOpen),
                enabled: single_sel || has_folder,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-settings",
                label: "Settings…",
                shortcut: "Ctrl+,",
                icon: Some(Icon::Settings),
                enabled: true,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-file-quit",
                label: "Quit",
                shortcut: "Ctrl+Q",
                icon: Some(Icon::Close),
                enabled: true,
                danger: false,
                active: false,
            }),
        ],
        ManagerMenuKind::Edit => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-copy",
                label: "Copy",
                shortcut: "Ctrl+C",
                icon: Some(Icon::Copy),
                enabled: has_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-paste",
                label: "Paste",
                shortcut: "Ctrl+V",
                icon: Some(Icon::Paste),
                enabled: has_folder,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-copy-to",
                label: "Copy To…",
                shortcut: "",
                icon: Some(Icon::Copy),
                enabled: has_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-move-to",
                label: "Move To…",
                shortcut: "",
                icon: Some(Icon::FolderPlus),
                enabled: has_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-duplicate",
                label: "Duplicate",
                shortcut: "",
                icon: Some(Icon::Duplicate),
                enabled: has_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-rename",
                label: "Rename…",
                shortcut: "F2",
                icon: Some(Icon::Rename),
                enabled: single_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-copy-path",
                label: "Copy Path",
                shortcut: "",
                icon: Some(Icon::Copy),
                enabled: single_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-trash",
                label: "Move to Trash",
                shortcut: "Del",
                icon: Some(Icon::Trash),
                enabled: has_sel,
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-delete-perm",
                label: "Delete Permanently…",
                shortcut: "Shift+Del",
                icon: Some(Icon::Trash),
                enabled: has_sel,
                danger: true,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-select-all",
                label: "Select All",
                shortcut: "Ctrl+A",
                icon: None,
                enabled: !state.entries.is_empty(),
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-edit-clear-sel",
                label: "Clear Selection",
                shortcut: "Esc",
                icon: None,
                enabled: has_sel,
                danger: false,
                active: false,
            }),
        ],
        ManagerMenuKind::View => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-grid",
                label: "Grid View",
                shortcut: "",
                icon: Some(Icon::ViewGrid),
                enabled: true,
                danger: false,
                active: state.view_mode == ManagerViewMode::Grid,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-list",
                label: "List View",
                shortcut: "",
                icon: Some(Icon::ViewList),
                enabled: true,
                danger: false,
                active: state.view_mode == ManagerViewMode::List,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-details",
                label: "Details View",
                shortcut: "",
                icon: Some(Icon::ViewTable),
                enabled: true,
                danger: false,
                active: state.view_mode == ManagerViewMode::Details,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-filter",
                label: "Filter Bar",
                shortcut: "Ctrl+F",
                icon: Some(Icon::Search),
                enabled: has_folder,
                danger: false,
                active: filter_bar_open,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-hidden",
                label: "Show Hidden Files",
                shortcut: "Ctrl+H",
                icon: Some(Icon::Eye),
                enabled: has_folder,
                danger: false,
                active: state.show_hidden,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-thumb-smaller",
                label: "Smaller Thumbnails",
                shortcut: "",
                icon: Some(Icon::ZoomOut),
                enabled: state.view_mode == ManagerViewMode::Grid
                    && step_thumb_size(scan_sz, -1).is_some(),
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-thumb-larger",
                label: "Larger Thumbnails",
                shortcut: "",
                icon: Some(Icon::ZoomIn),
                enabled: state.view_mode == ManagerViewMode::Grid
                    && step_thumb_size(scan_sz, 1).is_some(),
                danger: false,
                active: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-view-refresh",
                label: "Refresh Folder",
                shortcut: "F5",
                icon: Some(Icon::Refresh),
                enabled: has_folder,
                danger: false,
                active: false,
            }),
        ],
        ManagerMenuKind::Actions => {
            let can_transform =
                super::batch_dialogs::EligibilityStats::from_paths(&state.selection).eligible > 0
                    && !state.active_batch.as_ref().is_some_and(|b| b.running);
            let mut items = vec![
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "m-action-rotate",
                    label: "Rotate…",
                    shortcut: "",
                    icon: Some(Icon::RotateRight),
                    enabled: can_transform,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "m-action-flip",
                    label: "Flip…",
                    shortcut: "",
                    icon: Some(Icon::FlipHorizontal),
                    enabled: can_transform,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "m-action-resize",
                    label: "Resize…",
                    shortcut: "",
                    icon: Some(Icon::Sliders),
                    enabled: can_transform,
                    danger: false,
                    active: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "m-action-crop",
                    label: "Crop…",
                    shortcut: "",
                    icon: Some(Icon::Crop),
                    enabled: can_transform,
                    danger: false,
                    active: false,
                }),
            ];
            if !plugin_actions.is_empty() {
                items.push(PopupMenuEntry::Separator);
                for pa in plugin_actions {
                    items.push(PopupMenuEntry::Item(PopupMenuItem {
                        id: pa.id.as_str(),
                        label: pa.label.as_str(),
                        shortcut: "",
                        icon: pa.icon,
                        enabled: pa.enabled && can_transform,
                        danger: false,
                        active: false,
                    }));
                }
            }
            items
        }
        ManagerMenuKind::Window => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-win-quick-access",
                label: "Quick Access",
                shortcut: "",
                icon: Some(Icon::Star),
                enabled: true,
                danger: false,
                active: prefs.show_quick_access,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-win-explorer",
                label: "Explorer Tree",
                shortcut: "",
                icon: Some(Icon::Folder),
                enabled: true,
                danger: false,
                active: prefs.show_explorer,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-win-preview",
                label: "Preview",
                shortcut: "",
                icon: Some(Icon::ImageFile),
                enabled: true,
                danger: false,
                active: prefs.show_preview,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-win-info",
                label: "Info & Inspector",
                shortcut: "",
                icon: Some(Icon::Info),
                enabled: true,
                danger: false,
                active: prefs.show_info,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-win-fullscreen",
                label: "Fullscreen",
                shortcut: "F11",
                icon: Some(if fullscreen {
                    Icon::FullscreenExit
                } else {
                    Icon::Fullscreen
                }),
                enabled: true,
                danger: false,
                active: fullscreen,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "m-win-reset-layout",
                label: "Reset Panel Layout",
                shortcut: "",
                icon: Some(Icon::Refresh),
                enabled: true,
                danger: false,
                active: false,
            }),
        ],
        ManagerMenuKind::Help => vec![PopupMenuEntry::Item(PopupMenuItem {
            id: "m-help-shortcuts",
            label: "Keyboard Shortcuts",
            shortcut: "?",
            icon: Some(Icon::Info),
            enabled: true,
            danger: false,
            active: false,
        })],
        ManagerMenuKind::Sort | ManagerMenuKind::HeaderOverflow | ManagerMenuKind::Workspace => {
            Vec::new()
        }
    }
}

fn dispatch_menubar_popup_id(id: &str, state: &ManagerState, intents: &mut Vec<ManagerUiIntent>) {
    let sel = state.selection.clone();
    let single = sel.first().cloned();
    match id {
        "m-file-open-folder" => intents.push(ManagerUiIntent::OpenFolderDialogRequested),
        "m-file-new-folder" => intents.push(ManagerUiIntent::StartNewFolderRequested),
        "m-file-view-image" => {
            if let Some(p) = single {
                intents.push(ManagerUiIntent::OpenInViewerRequested(p));
            }
        }
        "m-file-open-with" => {
            if let Some(p) = single {
                intents.push(ManagerUiIntent::OpenWithRequested(p));
            }
        }
        "m-file-reveal" => {
            if let Some(p) = single.or_else(|| state.current_folder.clone()) {
                intents.push(ManagerUiIntent::RevealInFolderRequested(p));
            }
        }
        "m-file-settings" => intents.push(ManagerUiIntent::OpenSettings),
        "m-file-quit" => intents.push(ManagerUiIntent::QuitRequested),
        "m-edit-copy" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::CopyFilesRequested(sel));
            }
        }
        "m-edit-paste" => intents.push(ManagerUiIntent::PasteFilesRequested),
        "m-edit-copy-to" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::CopyToRequested(sel));
            }
        }
        "m-edit-move-to" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::MoveToRequested(sel));
            }
        }
        "m-edit-duplicate" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::DuplicateRequested(sel));
            }
        }
        "m-edit-rename" => {
            if let Some(p) = single {
                intents.push(ManagerUiIntent::StartRenameRequested(p));
            }
        }
        "m-edit-copy-path" => {
            if let Some(p) = single {
                intents.push(ManagerUiIntent::CopyPathRequested(p));
            }
        }
        "m-edit-trash" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::TrashRequested(sel));
            }
        }
        "m-edit-delete-perm" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::DeletePermanentlyPrompt(sel));
            }
        }
        "m-edit-select-all" => intents.push(ManagerUiIntent::SelectAllRequested),
        "m-edit-clear-sel" => intents.push(ManagerUiIntent::Domain(ManagerCommand::Select {
            paths: Vec::new(),
        })),
        "m-view-grid" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
            mode: ManagerViewMode::Grid,
        })),
        "m-view-list" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
            mode: ManagerViewMode::List,
        })),
        "m-view-details" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetViewMode {
            mode: ManagerViewMode::Details,
        })),
        "m-view-filter" => intents.push(ManagerUiIntent::ToggleFilterBar),
        "m-view-hidden" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetShowHidden {
            show: !state.show_hidden,
        })),
        "m-view-thumb-smaller" => {
            if let Some(prev) = step_thumb_size(to_scan_thumb(state.thumb_size), -1) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                    size: from_scan_thumb(prev),
                }));
            }
        }
        "m-view-thumb-larger" => {
            if let Some(next) = step_thumb_size(to_scan_thumb(state.thumb_size), 1) {
                intents.push(ManagerUiIntent::Domain(ManagerCommand::SetThumbSize {
                    size: from_scan_thumb(next),
                }));
            }
        }
        "m-view-refresh" => intents.push(ManagerUiIntent::Domain(ManagerCommand::Refresh)),
        "m-action-rotate" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::OpenBatchDialog(
                    manager_protocol::BatchActionKind::Rotate,
                    sel,
                ));
            }
        }
        "m-action-flip" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::OpenBatchDialog(
                    manager_protocol::BatchActionKind::Flip,
                    sel,
                ));
            }
        }
        "m-action-resize" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::OpenBatchDialog(
                    manager_protocol::BatchActionKind::Resize,
                    sel,
                ));
            }
        }
        "m-action-crop" => {
            if !sel.is_empty() {
                intents.push(ManagerUiIntent::OpenBatchDialog(
                    manager_protocol::BatchActionKind::Crop,
                    sel,
                ));
            }
        }
        "m-win-quick-access" => intents.push(ManagerUiIntent::ToggleQuickAccessPanel),
        "m-win-explorer" => intents.push(ManagerUiIntent::ToggleExplorerPanel),
        "m-win-preview" => intents.push(ManagerUiIntent::TogglePreviewPanel),
        "m-win-info" => intents.push(ManagerUiIntent::ToggleInfoPanel),
        "m-win-fullscreen" => intents.push(ManagerUiIntent::ToggleFullscreen),
        "m-win-reset-layout" => intents.push(ManagerUiIntent::ResetLayoutRequested),
        "m-help-shortcuts" => intents.push(ManagerUiIntent::OpenShortcuts),
        other => {
            if !other.starts_with("m-") {
                intents.push(ManagerUiIntent::PluginActionsMenuClicked(other.to_owned()));
            }
        }
    }
}

fn dispatch_sort_popup_id(id: &str, intents: &mut Vec<ManagerUiIntent>) {
    match id {
        "sort-name" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Name,
        })),
        "sort-modified" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Modified,
        })),
        "sort-size" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Size,
        })),
        "sort-kind" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortField {
            field: ManagerSortField::Kind,
        })),
        "order-asc" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortOrder {
            order: ManagerSortOrder::Asc,
        })),
        "order-desc" => intents.push(ManagerUiIntent::Domain(ManagerCommand::SetSortOrder {
            order: ManagerSortOrder::Desc,
        })),
        _ => {}
    }
}
