//! Editor MenuBar + Customizable Quick Actions (with Pin priority & responsive overflow)
//! + Appearance & Settings Popover (UI Rule #7: 2-tap toggle, `trigger_rect`, `trailing_check: true`,
//!   auto-close after selecting an option).

use comp_egui_kit::{
    Icon, MenubarItemSpec, PopupMenuEntry, PopupMenuItem, PopupMenuOptions, SegmentOption,
    ThemeMode, ToolbarEntry, ToolbarSlot, active_palette, build_toolbar_slots,
    distribute_spring_width_with_gap, measure_fixed_slots_width, menubar_row,
    popup_menu_with_options, resolve_overflow_with_priority, toolbar_icon_button,
    toolbar_separator_sized,
};
use comp_egui_viewport::SemanticCollector;
use editor_protocol::{
    AdjustmentSpec, AlignAxis, AlignKind, AlignReference, AutoAdjustmentKind, DistributeKind,
    EditorCommand, EditorQuickActionConfig, EditorQuickActionId, EditorState, EditorTool,
    FilterSpec, LayerKind, LayerMaskMode, PathBooleanOp, QuickTransformKind, TextLayerSpec,
    TransformTargetKind,
};
use egui::{Align, Context, Frame, Layout, Margin, Pos2, Rect, Stroke, Ui, Vec2};

use super::{
    ColorPickerTarget, EditorMenuKind, EditorUiIntent, TOOLBAR_BTN_SIZE, TransformMode,
    push_semantic,
};
use crate::ui_prefs::EditorUiPrefs;

/// Metadata for a plugin-contributed dock panel surfaced in `Tools` and `Window` menus.
#[derive(Debug, Clone)]
pub struct PluginMenuPanelRef {
    pub unique_id: String,
    pub title: String,
}

const MENU_SPECS: [(EditorMenuKind, &str, &str); 11] = [
    (EditorMenuKind::File, "menu-file", "File"),
    (EditorMenuKind::Edit, "menu-edit", "Edit"),
    (EditorMenuKind::Image, "menu-image", "Image"),
    (EditorMenuKind::Layer, "menu-layer", "Layer"),
    (EditorMenuKind::Path, "menu-path", "Path"),
    (EditorMenuKind::Select, "menu-select", "Select"),
    (EditorMenuKind::Filter, "menu-filter", "Filter"),
    (EditorMenuKind::Tools, "menu-tools", "Tools"),
    (EditorMenuKind::View, "menu-view", "View"),
    (EditorMenuKind::Window, "menu-window", "Window"),
    (EditorMenuKind::Help, "menu-help", "Help"),
];

pub fn quick_action_icon(id: EditorQuickActionId) -> Icon {
    match id {
        EditorQuickActionId::Separator => Icon::Separator,
        EditorQuickActionId::Spring => Icon::Move,
        EditorQuickActionId::NewDocument => Icon::NewFile,
        EditorQuickActionId::OpenFile => Icon::OpenFile,
        EditorQuickActionId::Save => Icon::Save,
        EditorQuickActionId::Export => Icon::Export,
        EditorQuickActionId::Undo => Icon::Undo,
        EditorQuickActionId::Redo => Icon::Redo,
        EditorQuickActionId::ResetDocument => Icon::Refresh,
        EditorQuickActionId::AddLayer => Icon::Plus,
        EditorQuickActionId::ZoomOut => Icon::ZoomOut,
        EditorQuickActionId::ZoomIn => Icon::ZoomIn,
        EditorQuickActionId::FitView => Icon::FitView,
        EditorQuickActionId::ActualSize => Icon::ActualSize,
        EditorQuickActionId::ToggleRulers => Icon::Ruler,
        EditorQuickActionId::ToggleGuides => Icon::Guides,
        EditorQuickActionId::ToggleGrid => Icon::Grid,
        EditorQuickActionId::ToggleSnap => Icon::Magnet,
        EditorQuickActionId::QuickColor => Icon::ColorTune,
    }
}

fn quick_action_state(id: EditorQuickActionId, state: &EditorState) -> (bool, bool) {
    let doc = state.active_document();
    let has_doc = doc.is_some();
    match id {
        EditorQuickActionId::Separator | EditorQuickActionId::Spring => (false, false),
        EditorQuickActionId::NewDocument | EditorQuickActionId::OpenFile => (false, true),
        EditorQuickActionId::Save | EditorQuickActionId::Export => (false, has_doc),
        EditorQuickActionId::Undo => (false, doc.map(|d| d.can_undo).unwrap_or(false)),
        EditorQuickActionId::Redo => (false, doc.map(|d| d.can_redo).unwrap_or(false)),
        EditorQuickActionId::ResetDocument => (false, doc.map(|d| d.can_undo).unwrap_or(false)),
        EditorQuickActionId::AddLayer
        | EditorQuickActionId::ZoomOut
        | EditorQuickActionId::ZoomIn
        | EditorQuickActionId::FitView
        | EditorQuickActionId::ActualSize => (false, has_doc),
        EditorQuickActionId::ToggleRulers => (state.show_rulers, true),
        EditorQuickActionId::ToggleGuides => (state.show_guides, true),
        EditorQuickActionId::ToggleGrid => (state.show_grid, true),
        EditorQuickActionId::ToggleSnap => (state.snap_enabled, true),
        EditorQuickActionId::QuickColor => (false, true),
    }
}

fn trigger_quick_action(id: EditorQuickActionId, intents: &mut Vec<EditorUiIntent>) {
    match id {
        EditorQuickActionId::Separator | EditorQuickActionId::Spring => {}
        EditorQuickActionId::NewDocument => intents.push(EditorUiIntent::OpenNewDocModal),
        EditorQuickActionId::OpenFile => intents.push(EditorUiIntent::OpenFileDialog),
        EditorQuickActionId::Save => intents.push(EditorUiIntent::SaveDialog),
        EditorQuickActionId::Export => intents.push(EditorUiIntent::ExportDialog),
        EditorQuickActionId::Undo => intents.push(EditorUiIntent::Command(EditorCommand::Undo)),
        EditorQuickActionId::Redo => intents.push(EditorUiIntent::Command(EditorCommand::Redo)),
        EditorQuickActionId::ResetDocument => {
            intents.push(EditorUiIntent::Command(EditorCommand::JumpHistory {
                index: 0,
            }))
        }
        EditorQuickActionId::AddLayer => {
            intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                name: None,
            }))
        }
        EditorQuickActionId::ZoomOut => intents.push(EditorUiIntent::ZoomOut),
        EditorQuickActionId::ZoomIn => intents.push(EditorUiIntent::ZoomIn),
        EditorQuickActionId::FitView => intents.push(EditorUiIntent::ZoomFit),
        EditorQuickActionId::ActualSize => intents.push(EditorUiIntent::ZoomActualSize),
        EditorQuickActionId::ToggleRulers => {
            intents.push(EditorUiIntent::Command(EditorCommand::ToggleRulers))
        }
        EditorQuickActionId::ToggleGuides => {
            intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides))
        }
        EditorQuickActionId::ToggleGrid => {
            intents.push(EditorUiIntent::Command(EditorCommand::ToggleGrid))
        }
        EditorQuickActionId::ToggleSnap => {
            intents.push(EditorUiIntent::Command(EditorCommand::ToggleSnap))
        }
        EditorQuickActionId::QuickColor => {
            intents.push(EditorUiIntent::ToggleQuickColorPopover {
                target: None,
                anchor: Pos2::new(360.0, 40.0),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_top_bar(
    ctx: &Context,
    ui: &mut Ui,
    state: &EditorState,
    prefs: &mut EditorUiPrefs,
    quick_cfg: &EditorQuickActionConfig,
    _is_fullscreen: bool,
    active_menu: &mut Option<EditorMenuKind>,
    menu_anchors: &mut Vec<(EditorMenuKind, Pos2, Rect)>,
    overflow_open: &mut bool,
    overflow_anchor: &mut Option<(Pos2, Rect)>,
    appearance_anchor: &mut Option<(Pos2, Rect)>,
    plugin_panels: &[PluginMenuPanelRef],
    semantics: &mut SemanticCollector,
) -> (Vec<EditorUiIntent>, bool) {
    let mut intents = Vec::new();
    let mut prefs_changed = false;
    let pal = active_palette(ctx);

    let mut overflow_items: Vec<EditorQuickActionId> = Vec::new();

    let bar_resp = Frame::NONE
        .fill(pal.bg_surface)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_min_height(28.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                // 1. Desktop Menu Bar
                let specs: Vec<MenubarItemSpec<'_>> = MENU_SPECS
                    .iter()
                    .map(|&(kind, id, label)| MenubarItemSpec {
                        id,
                        label,
                        active: *active_menu == Some(kind),
                    })
                    .collect();
                let mb = menubar_row(ui, &specs);
                menu_anchors.clear();
                for (i, &(kind, id, label)) in MENU_SPECS.iter().enumerate() {
                    if let Some(&r) = mb.item_rects.get(i) {
                        menu_anchors.push((kind, Pos2::new(r.left(), r.bottom() + 2.0), r));
                        push_semantic(
                            semantics,
                            id,
                            "menuitem",
                            label,
                            r,
                            *active_menu == Some(kind),
                        );
                    }
                }
                if let Some(clicked_idx) = mb.clicked_index {
                    let kind = MENU_SPECS[clicked_idx].0;
                    if *active_menu == Some(kind) {
                        *active_menu = None;
                    } else {
                        *active_menu = Some(kind);
                        *overflow_open = false;
                    }
                } else if let Some(hov_idx) = mb.hovered_index
                    && let Some(cur) = *active_menu
                    && cur != EditorMenuKind::Appearance
                {
                    *active_menu = Some(MENU_SPECS[hov_idx].0);
                }

                toolbar_separator_sized(ui, 8.0, 16.0);

                // 2. Responsive Quick Actions with Spring & Pin priority
                let right_reserve = 56.0;
                let avail_w = (ui.available_width() - right_reserve).max(0.0);
                let entries: Vec<ToolbarEntry<EditorQuickActionId>> = quick_cfg
                    .active
                    .iter()
                    .map(|&id| match id {
                        EditorQuickActionId::Separator => ToolbarEntry::Separator,
                        EditorQuickActionId::Spring => ToolbarEntry::Spring,
                        _ => ToolbarEntry::Action(id),
                    })
                    .collect();
                let demotion_order: Vec<EditorQuickActionId> = quick_cfg
                    .active
                    .iter()
                    .copied()
                    .rev()
                    .filter(|&id| {
                        !matches!(
                            id,
                            EditorQuickActionId::Separator | EditorQuickActionId::Spring
                        )
                    })
                    .collect();
                let hidden_actions = resolve_overflow_with_priority(
                    avail_w,
                    0.0,
                    14.0,
                    &entries,
                    &demotion_order,
                    |_| true,
                    |id| quick_cfg.pinned.contains(&id),
                    TOOLBAR_BTN_SIZE,
                    TOOLBAR_BTN_SIZE,
                    4.0,
                    6.0,
                );
                overflow_items = hidden_actions.clone();
                let slots = build_toolbar_slots(&entries, &hidden_actions);
                let has_overflow = !overflow_items.is_empty();
                let fixed_w = measure_fixed_slots_width(
                    &slots,
                    has_overflow.then_some(TOOLBAR_BTN_SIZE),
                    TOOLBAR_BTN_SIZE,
                    4.0,
                    6.0,
                );
                let spring_w =
                    distribute_spring_width_with_gap(avail_w, fixed_w, 4.0, &slots, has_overflow);

                let mut need_sep = false;
                for slot in &slots {
                    match slot {
                        ToolbarSlot::Spring => {
                            if spring_w > 0.5 {
                                ui.allocate_exact_size(
                                    Vec2::new(spring_w, TOOLBAR_BTN_SIZE),
                                    egui::Sense::hover(),
                                );
                            }
                            need_sep = false;
                        }
                        ToolbarSlot::Group(acts) if !acts.is_empty() => {
                            if need_sep {
                                toolbar_separator_sized(ui, 6.0, 16.0);
                            }
                            for &act in acts {
                                let (selected, enabled) = quick_action_state(act, state);
                                let resp = toolbar_icon_button(
                                    ui,
                                    quick_action_icon(act),
                                    selected,
                                    enabled,
                                    act.label(),
                                    TOOLBAR_BTN_SIZE,
                                );
                                if resp.clicked() {
                                    if act == EditorQuickActionId::QuickColor {
                                        intents.push(EditorUiIntent::ToggleQuickColorPopover {
                                            target: None,
                                            anchor: Pos2::new(
                                                resp.rect.left(),
                                                resp.rect.bottom() + 4.0,
                                            ),
                                        });
                                    } else {
                                        trigger_quick_action(act, &mut intents);
                                    }
                                }
                            }
                            need_sep = true;
                        }
                        ToolbarSlot::Group(_) => {}
                    }
                }

                if !overflow_items.is_empty() {
                    let ov_resp = toolbar_icon_button(
                        ui,
                        Icon::MoreHorizontal,
                        *overflow_open,
                        true,
                        "More Quick Actions",
                        TOOLBAR_BTN_SIZE,
                    );
                    *overflow_anchor = Some((
                        Pos2::new(ov_resp.rect.left(), ov_resp.rect.bottom() + 2.0),
                        ov_resp.rect,
                    ));
                    if ov_resp.clicked() {
                        *overflow_open = !*overflow_open;
                        if *overflow_open {
                            *active_menu = None;
                        }
                    }
                } else {
                    *overflow_open = false;
                }

                // 3. Right utility button: Appearance/Settings
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let app_active = *active_menu == Some(EditorMenuKind::Appearance);
                    let app_resp = toolbar_icon_button(
                        ui,
                        Icon::Settings,
                        app_active,
                        true,
                        "Appearance & Settings",
                        TOOLBAR_BTN_SIZE,
                    );
                    *appearance_anchor = Some((
                        Pos2::new(app_resp.rect.right(), app_resp.rect.bottom() + 4.0),
                        app_resp.rect,
                    ));
                    push_semantic(
                        semantics,
                        "btn-appearance-settings",
                        "button",
                        "Appearance & Settings",
                        app_resp.rect,
                        app_active,
                    );
                    if app_resp.clicked() {
                        *active_menu = if app_active {
                            None
                        } else {
                            Some(EditorMenuKind::Appearance)
                        };
                        *overflow_open = false;
                    }
                });
            });
        })
        .response;
    ui.painter().hline(
        bar_resp.rect.x_range(),
        bar_resp.rect.bottom() - 0.5,
        Stroke::new(1.0, pal.border),
    );

    if *overflow_open && let Some((pos, trig)) = *overflow_anchor {
        let entries: Vec<PopupMenuEntry<'_>> = overflow_items
            .iter()
            .map(|&act| {
                let (selected, enabled) = quick_action_state(act, state);
                PopupMenuEntry::Item(PopupMenuItem {
                    id: act.label(),
                    label: act.label(),
                    shortcut: "",
                    icon: Some(quick_action_icon(act)),
                    enabled,
                    active: selected,
                    danger: false,
                })
            })
            .collect();
        let out = popup_menu_with_options(
            ctx,
            "editor_quick_overflow",
            pos,
            &entries,
            overflow_open,
            PopupMenuOptions {
                trigger_rect: Some(trig),
                trailing_check: false,
                stay_open_ids: &[],
            },
        );
        if let Some(clicked_lbl) = out.clicked_id.as_deref()
            && let Some(&act) = overflow_items.iter().find(|a| a.label() == clicked_lbl)
        {
            trigger_quick_action(act, &mut intents);
        }
    }

    if let Some(kind) = *active_menu {
        if kind == EditorMenuKind::Appearance {
            if let Some((pos, trig)) = *appearance_anchor
                && render_appearance_popover(
                    ctx,
                    pos,
                    trig,
                    state,
                    prefs,
                    active_menu,
                    &mut intents,
                    semantics,
                )
            {
                prefs_changed = true;
            }
        } else if let Some(&(_, pos, trig)) = menu_anchors.iter().find(|(k, _, _)| *k == kind) {
            render_desktop_menu(
                ctx,
                kind,
                pos,
                trig,
                state,
                prefs,
                plugin_panels,
                active_menu,
                &mut intents,
            );
        }
    }

    (intents, prefs_changed)
}

#[allow(clippy::too_many_arguments)]
fn render_appearance_popover(
    ctx: &Context,
    pos: Pos2,
    trigger_rect: Rect,
    state: &EditorState,
    prefs: &mut EditorUiPrefs,
    active_menu: &mut Option<EditorMenuKind>,
    intents: &mut Vec<EditorUiIntent>,
    semantics: &mut SemanticCollector,
) -> bool {
    let mut prefs_changed = false;
    let mut is_open = true;

    let theme_segs = [
        SegmentOption {
            id: "pop-theme-dark",
            label: "Dark",
            icon: None,
            tooltip: "Studio Dark",
        },
        SegmentOption {
            id: "pop-theme-light",
            label: "Light",
            icon: None,
            tooltip: "Studio Light",
        },
        SegmentOption {
            id: "pop-theme-system",
            label: "System",
            icon: None,
            tooltip: "Follow OS theme",
        },
    ];
    let theme_idx = match prefs.theme_mode {
        ThemeMode::Dark => 0,
        ThemeMode::Light => 1,
        ThemeMode::System => 2,
    };

    let has_doc = state.active_document().is_some();
    let has_source_path = state
        .active_document()
        .and_then(|d| d.path.as_ref().or(d.save_path.as_ref()))
        .is_some();
    let more_tools = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "more-import-layer",
            label: "Import as Layer…",
            shortcut: "",
            icon: Some(Icon::Layers),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "more-new-from-clip",
            label: "New Doc from Clipboard",
            shortcut: "",
            icon: Some(Icon::Copy),
            enabled: true,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "more-export",
            label: "Export…",
            shortcut: "Ctrl+Shift+E",
            icon: Some(Icon::Export),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "more-open-viewer",
            label: "Open in Viewer",
            shortcut: "",
            icon: Some(Icon::Viewer),
            enabled: has_source_path,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "more-reveal-manager",
            label: "Reveal in Manager",
            shortcut: "",
            icon: Some(Icon::FolderOpen),
            enabled: has_source_path,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "more-fullscreen",
            label: "Toggle Fullscreen",
            shortcut: "F11",
            icon: Some(Icon::Fullscreen),
            enabled: true,
            active: false,
            danger: false,
        }),
    ];

    let entries = [
        PopupMenuEntry::Segmented {
            items: &theme_segs,
            selected: theme_idx,
        },
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "toggle-layers",
            label: "Layers Panel",
            shortcut: "",
            icon: Some(Icon::Layers),
            enabled: true,
            active: prefs.is_panel_open("layers"),
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "toggle-history",
            label: "History Panel",
            shortcut: "",
            icon: Some(Icon::History),
            enabled: true,
            active: prefs.is_panel_open("history"),
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "toggle-rulers",
            label: "Rulers",
            shortcut: "Ctrl+R",
            icon: Some(Icon::Ruler),
            enabled: true,
            active: state.show_rulers,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "toggle-guides",
            label: "Guides",
            shortcut: "Ctrl+;",
            icon: Some(Icon::Guides),
            enabled: true,
            active: state.show_guides,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "toggle-grid",
            label: "Pixel Grid",
            shortcut: "Ctrl+'",
            icon: Some(Icon::Grid),
            enabled: true,
            active: state.show_grid,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "reset-layout",
            label: "Reset Panel Layout",
            shortcut: "",
            icon: Some(Icon::Refresh),
            enabled: true,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Submenu {
            id: "more-tools",
            label: "More Tools",
            icon: Some(Icon::Settings),
            enabled: true,
            items: &more_tools,
        },
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "open-settings",
            label: "Settings…",
            shortcut: "Ctrl+,",
            icon: Some(Icon::Settings),
            enabled: true,
            active: false,
            danger: false,
        }),
    ];

    let out = popup_menu_with_options(
        ctx,
        "editor_appearance_popover",
        pos,
        &entries,
        &mut is_open,
        PopupMenuOptions {
            trigger_rect: Some(trigger_rect),
            stay_open_ids: &[],
            trailing_check: true,
        },
    );

    if is_open {
        for (id, rect) in &out.item_rects {
            let selected = match id.as_str() {
                "pop-theme-dark" => prefs.theme_mode == ThemeMode::Dark,
                "pop-theme-light" => prefs.theme_mode == ThemeMode::Light,
                "pop-theme-system" => prefs.theme_mode == ThemeMode::System,
                "toggle-layers" => prefs.is_panel_open("layers"),
                "toggle-history" => prefs.is_panel_open("history"),
                "toggle-rulers" => state.show_rulers,
                "toggle-guides" => state.show_guides,
                "toggle-grid" => state.show_grid,
                _ => false,
            };
            push_semantic(
                semantics,
                id.clone(),
                "menuitem",
                id.clone(),
                *rect,
                selected,
            );
        }
    }

    if let Some(id) = out.clicked_id.as_deref() {
        match id {
            "pop-theme-dark" => {
                prefs.theme_mode = ThemeMode::Dark;
                prefs_changed = true;
            }
            "pop-theme-light" => {
                prefs.theme_mode = ThemeMode::Light;
                prefs_changed = true;
            }
            "pop-theme-system" => {
                prefs.theme_mode = ThemeMode::System;
                prefs_changed = true;
            }
            "toggle-layers" => {
                prefs.show_layers_panel = !prefs.show_layers_panel;
                prefs_changed = true;
            }
            "toggle-history" => {
                prefs.show_history_panel = !prefs.show_history_panel;
                prefs_changed = true;
            }
            "toggle-rulers" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleRulers)),
            "toggle-guides" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides)),
            "toggle-grid" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleGrid)),
            "reset-layout" => intents.push(EditorUiIntent::ResetPanelLayout),
            "more-import-layer" => intents.push(EditorUiIntent::ImportLayerDialog),
            "more-new-from-clip" => intents.push(EditorUiIntent::NewDocumentFromClipboardRequested),
            "more-export" => intents.push(EditorUiIntent::ExportDialog),
            "more-open-viewer" => intents.push(EditorUiIntent::OpenInViewerRequested),
            "more-reveal-manager" => intents.push(EditorUiIntent::RevealInManagerRequested),
            "more-fullscreen" => intents.push(EditorUiIntent::ToggleFullscreen),
            "open-settings" => intents.push(EditorUiIntent::OpenSettingsDialog),
            other => {
                if let Some(uid) = other.strip_prefix("plugin-panel:") {
                    intents.push(EditorUiIntent::TogglePluginPanel(uid.to_owned()));
                }
            }
        }
    }

    if !is_open {
        *active_menu = None;
    }
    prefs_changed
}

#[allow(clippy::too_many_arguments)]
fn render_desktop_menu(
    ctx: &Context,
    kind: EditorMenuKind,
    pos: Pos2,
    trigger_rect: Rect,
    state: &EditorState,
    prefs: &mut EditorUiPrefs,
    plugin_panels: &[PluginMenuPanelRef],
    active_menu: &mut Option<EditorMenuKind>,
    intents: &mut Vec<EditorUiIntent>,
) {
    let mut is_open = true;
    let doc = state.active_document();
    let has_doc = doc.is_some();
    let has_doc_path = doc
        .and_then(|d| d.save_path.as_deref().or(d.path.as_deref()))
        .is_some();
    let has_raster_layer = doc
        .and_then(|d| {
            d.active_layer_id
                .and_then(|aid| d.layers.iter().find(|l| l.id == aid))
        })
        .is_some_and(|l| l.kind == editor_protocol::LayerKind::Raster && l.pixel_tile_count > 0);
    let can_undo = doc.map(|d| d.can_undo).unwrap_or(false);
    let can_redo = doc.map(|d| d.can_redo).unwrap_or(false);
    let active_layer = doc.and_then(|d| {
        d.active_layer_id
            .and_then(|aid| d.layers.iter().find(|l| l.id == aid))
    });
    let has_selection = doc.is_some_and(|d| d.selection.is_some());
    let can_reselect = doc.is_some_and(|d| d.can_reselect);
    let can_write_layer = active_layer.is_some_and(|l| !l.locked);
    let plugin_panel_entries: Vec<(String, &str, bool)> = plugin_panels
        .iter()
        .map(|p| {
            (
                format!("plugin-panel:{}", p.unique_id),
                p.title.as_str(),
                prefs.is_panel_open(&p.unique_id),
            )
        })
        .collect();

    let layer_pos =
        doc.and_then(|d| active_layer.and_then(|al| d.layers.iter().position(|l| l.id == al.id)));
    let layer_count = doc.map(|d| d.layers.len()).unwrap_or(0);
    let can_up = layer_pos.is_some_and(|p| p + 1 < layer_count);
    let can_down = layer_pos.is_some_and(|p| p > 0);
    let has_mask = active_layer.is_some_and(|l| l.has_mask);
    let mask_enabled = active_layer.is_some_and(|l| l.mask_enabled);
    let mask_linked = active_layer.is_some_and(|l| l.mask_linked);
    let is_clipped = active_layer.is_some_and(|l| l.clipped_to_below);

    let layer_new_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-layer-dialog",
            label: "Layer…",
            shortcut: "Ctrl+Shift+N",
            icon: Some(Icon::Plus),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "add-layer",
            label: "Quick Empty Layer",
            shortcut: "Ctrl+Shift+Alt+N",
            icon: Some(Icon::Plus),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "add-vector-layer",
            label: "Vector Layer",
            shortcut: "",
            icon: Some(Icon::Shape),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "layer-via-copy",
            label: "Layer via Copy",
            shortcut: "Ctrl+J",
            icon: Some(Icon::Copy),
            enabled: has_selection && active_layer.is_some(),
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "add-text-layer",
            label: "Text Layer",
            shortcut: "T",
            icon: Some(Icon::Text),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "add-layer-group",
            label: "Layer Group",
            shortcut: "Ctrl+G",
            icon: Some(Icon::FolderOpen),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "layer-via-cut",
            label: "Layer via Cut",
            shortcut: "Ctrl+Shift+J",
            icon: Some(Icon::Crop),
            enabled: has_selection && can_write_layer,
            active: false,
            danger: false,
        }),
    ];
    let can_rasterize_layer =
        active_layer.is_some_and(|l| matches!(l.kind, LayerKind::Vector | LayerKind::Text));
    let can_adjust_pixels = has_doc && can_write_layer;
    let can_filter_pixels = has_doc
        && can_write_layer
        && (has_raster_layer
            || (doc
                .is_some_and(|d| d.active_edit_target == editor_protocol::LayerEditTarget::Mask)
                && has_mask));
    let image_adjustments_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-bc",
            label: "Brightness / Contrast…",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-exposure",
            label: "Exposure…",
            shortcut: "",
            icon: Some(Icon::Exposure),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-levels",
            label: "Levels…",
            shortcut: "Ctrl+L",
            icon: Some(Icon::Histogram),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-curves",
            label: "Curves…",
            shortcut: "Ctrl+M",
            icon: Some(Icon::Curves),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-hsl",
            label: "Hue / Saturation…",
            shortcut: "Ctrl+U",
            icon: Some(Icon::ColorTune),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-color-balance",
            label: "Color Balance…",
            shortcut: "Ctrl+B",
            icon: Some(Icon::Sliders),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-vibrance",
            label: "Vibrance…",
            shortcut: "",
            icon: Some(Icon::ColorTune),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-bw",
            label: "Black & White…",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-invert",
            label: "Invert",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-desaturate",
            label: "Desaturate",
            shortcut: "Ctrl+Shift+U",
            icon: Some(Icon::SunContrast),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-threshold",
            label: "Threshold…",
            shortcut: "",
            icon: Some(Icon::Histogram),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "adj-posterize",
            label: "Posterize…",
            shortcut: "",
            icon: Some(Icon::Mosaic),
            enabled: can_adjust_pixels,
            active: false,
            danger: false,
        }),
    ];
    let layer_new_adj_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-all",
            label: "All Adjustments…",
            shortcut: "",
            icon: Some(Icon::Sliders),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-bc",
            label: "Brightness / Contrast…",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-exposure",
            label: "Exposure…",
            shortcut: "",
            icon: Some(Icon::Exposure),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-levels",
            label: "Levels…",
            shortcut: "",
            icon: Some(Icon::Histogram),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-curves",
            label: "Curves…",
            shortcut: "",
            icon: Some(Icon::Curves),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-hsl",
            label: "Hue / Saturation…",
            shortcut: "",
            icon: Some(Icon::ColorTune),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-cb",
            label: "Color Balance…",
            shortcut: "",
            icon: Some(Icon::Sliders),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-vibrance",
            label: "Vibrance…",
            shortcut: "",
            icon: Some(Icon::ColorTune),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-bw",
            label: "Black & White…",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-invert",
            label: "Invert",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-desaturate",
            label: "Desaturate",
            shortcut: "",
            icon: Some(Icon::SunContrast),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-threshold",
            label: "Threshold…",
            shortcut: "",
            icon: Some(Icon::Histogram),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "new-adj-posterize",
            label: "Posterize…",
            shortcut: "",
            icon: Some(Icon::Mosaic),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
    ];
    let layer_align_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "align-left",
            label: "Left Edges",
            shortcut: "",
            icon: Some(Icon::AlignLeft),
            enabled: can_write_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "align-center-x",
            label: "Horizontal Centers",
            shortcut: "",
            icon: Some(Icon::AlignCenterH),
            enabled: can_write_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "align-right",
            label: "Right Edges",
            shortcut: "",
            icon: Some(Icon::AlignRight),
            enabled: can_write_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "align-top",
            label: "Top Edges",
            shortcut: "",
            icon: Some(Icon::AlignTop),
            enabled: can_write_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "align-center-y",
            label: "Vertical Centers",
            shortcut: "",
            icon: Some(Icon::AlignCenterV),
            enabled: can_write_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "align-bottom",
            label: "Bottom Edges",
            shortcut: "",
            icon: Some(Icon::AlignBottom),
            enabled: can_write_layer,
            active: false,
            danger: false,
        }),
    ];
    let can_distribute = doc.is_some_and(|d| d.selected_layer_ids.len() >= 3);
    let layer_distribute_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "dist-spacing-h",
            label: "Horizontal Spacing",
            shortcut: "",
            icon: Some(Icon::DistributeH),
            enabled: can_distribute,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "dist-spacing-v",
            label: "Vertical Spacing",
            shortcut: "",
            icon: Some(Icon::DistributeV),
            enabled: can_distribute,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "dist-center-x",
            label: "Horizontal Centers",
            shortcut: "",
            icon: Some(Icon::AlignCenterH),
            enabled: can_distribute,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "dist-center-y",
            label: "Vertical Centers",
            shortcut: "",
            icon: Some(Icon::AlignCenterV),
            enabled: can_distribute,
            active: false,
            danger: false,
        }),
    ];
    let filter_blur_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-gaussian-blur",
            label: "Gaussian Blur…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-box-blur",
            label: "Box Blur…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-motion-blur",
            label: "Motion Blur…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
    ];
    let filter_sharpen_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-unsharp-mask",
            label: "Unsharp Mask…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-sharpen",
            label: "Sharpen…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-high-pass",
            label: "High Pass…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
    ];
    let filter_noise_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-add-noise",
            label: "Add Noise…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-median",
            label: "Median…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
    ];
    let filter_stylize_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-mosaic",
            label: "Mosaic / Pixelate…",
            shortcut: "",
            icon: None,
            enabled: can_filter_pixels,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "flt-vignette",
            label: "Vignette…",
            shortcut: "",
            icon: None,
            enabled: has_raster_layer && can_write_layer,
            active: false,
            danger: false,
        }),
    ];
    let can_transform_layer = has_doc && active_layer.is_some_and(|l| !l.locked);
    let edit_transform_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-scale",
            label: "Scale",
            shortcut: "",
            icon: Some(Icon::ActualSize),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-rotate",
            label: "Rotate",
            shortcut: "",
            icon: Some(Icon::Refresh),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-skew",
            label: "Skew",
            shortcut: "",
            icon: Some(Icon::Sliders),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-distort",
            label: "Distort",
            shortcut: "",
            icon: Some(Icon::Shape),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-perspective",
            label: "Perspective",
            shortcut: "",
            icon: Some(Icon::Shape),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-warp",
            label: "Warp (Mesh)",
            shortcut: "",
            icon: Some(Icon::Grid),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-rot-180",
            label: "Rotate 180°",
            shortcut: "",
            icon: Some(Icon::Refresh),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-rot-90cw",
            label: "Rotate 90° Clockwise",
            shortcut: "",
            icon: Some(Icon::RotateRight),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-rot-90ccw",
            label: "Rotate 90° Counter Clockwise",
            shortcut: "",
            icon: Some(Icon::RotateLeft),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-flip-h",
            label: "Flip Horizontal",
            shortcut: "",
            icon: Some(Icon::FlipHorizontal),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "xform-flip-v",
            label: "Flip Vertical",
            shortcut: "",
            icon: Some(Icon::FlipVertical),
            enabled: can_transform_layer,
            active: false,
            danger: false,
        }),
    ];
    let img_rotation_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "img-rot-180",
            label: "180°",
            shortcut: "",
            icon: Some(Icon::Refresh),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "img-rot-90cw",
            label: "90° Clockwise",
            shortcut: "",
            icon: Some(Icon::RotateRight),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "img-rot-90ccw",
            label: "90° Counter Clockwise",
            shortcut: "",
            icon: Some(Icon::RotateLeft),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "img-flip-h",
            label: "Flip Canvas Horizontal",
            shortcut: "",
            icon: Some(Icon::FlipHorizontal),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "img-flip-v",
            label: "Flip Canvas Vertical",
            shortcut: "",
            icon: Some(Icon::FlipVertical),
            enabled: has_doc,
            active: false,
            danger: false,
        }),
    ];

    let layer_mask_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-reveal-all",
            label: "Reveal All",
            shortcut: "",
            icon: Some(Icon::Mask),
            enabled: active_layer.is_some() && !has_mask,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-hide-all",
            label: "Hide All",
            shortcut: "",
            icon: Some(Icon::Mask),
            enabled: active_layer.is_some() && !has_mask,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-reveal-sel",
            label: "Reveal Selection",
            shortcut: "",
            icon: Some(Icon::Mask),
            enabled: has_selection && active_layer.is_some() && !has_mask,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-hide-sel",
            label: "Hide Selection",
            shortcut: "",
            icon: Some(Icon::Mask),
            enabled: has_selection && active_layer.is_some() && !has_mask,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Separator,
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-delete",
            label: "Delete",
            shortcut: "",
            icon: Some(Icon::Trash),
            enabled: has_mask,
            active: false,
            danger: true,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-apply",
            label: "Apply",
            shortcut: "",
            icon: Some(Icon::Check),
            enabled: has_mask && can_write_layer,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-toggle-enable",
            label: if mask_enabled { "Disable" } else { "Enable" },
            shortcut: "",
            icon: Some(Icon::Eye),
            enabled: has_mask,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-toggle-link",
            label: if mask_linked { "Unlink" } else { "Link" },
            shortcut: "",
            icon: Some(Icon::Layers),
            enabled: has_mask,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "mask-invert",
            label: "Invert Mask",
            shortcut: "Ctrl+I",
            icon: Some(Icon::SwapColors),
            enabled: has_mask,
            active: false,
            danger: false,
        }),
    ];
    let layer_arrange_sub = [
        PopupMenuEntry::Item(PopupMenuItem {
            id: "arrange-front",
            label: "Bring to Front",
            shortcut: "Ctrl+Shift+]",
            icon: Some(Icon::ArrowUp),
            enabled: can_up,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "arrange-forward",
            label: "Bring Forward",
            shortcut: "Ctrl+]",
            icon: Some(Icon::ArrowUp),
            enabled: can_up,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "arrange-backward",
            label: "Send Backward",
            shortcut: "Ctrl+[",
            icon: Some(Icon::ArrowDown),
            enabled: can_down,
            active: false,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "arrange-back",
            label: "Send to Back",
            shortcut: "Ctrl+Shift+[",
            icon: Some(Icon::ArrowDown),
            enabled: can_down,
            active: false,
            danger: false,
        }),
    ];

    let entries: Vec<PopupMenuEntry<'_>> = match kind {
        EditorMenuKind::File => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "new-doc",
                label: "New…",
                shortcut: "Ctrl+N",
                icon: Some(Icon::NewFile),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "new-from-clip",
                label: "New from Clipboard",
                shortcut: "",
                icon: Some(Icon::Paste),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "open-file",
                label: "Open…",
                shortcut: "Ctrl+O",
                icon: Some(Icon::OpenFile),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "import-layer",
                label: "Place Embedded (Import Layer)…",
                shortcut: "",
                icon: Some(Icon::ImageFile),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "close-doc",
                label: "Close",
                shortcut: "Ctrl+W",
                icon: Some(Icon::Close),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "close-all",
                label: "Close All",
                shortcut: "Ctrl+Alt+W",
                icon: Some(Icon::Close),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "save",
                label: "Save",
                shortcut: "Ctrl+S",
                icon: Some(Icon::Save),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "save-as",
                label: "Save As…",
                shortcut: "Ctrl+Shift+S",
                icon: Some(Icon::Save),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "rename-tab",
                label: "Rename Tab…",
                shortcut: "",
                icon: Some(Icon::Edit),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "rename-file",
                label: "Rename File…",
                shortcut: "",
                icon: Some(Icon::Edit),
                enabled: has_doc_path,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "export",
                label: "Export…",
                shortcut: "Ctrl+Shift+E",
                icon: Some(Icon::Export),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "open-viewer",
                label: "Open in Image Viewer",
                shortcut: "",
                icon: Some(Icon::Viewer),
                enabled: has_doc_path,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "reveal-manager",
                label: "Reveal in File Manager",
                shortcut: "",
                icon: Some(Icon::FolderOpen),
                enabled: has_doc_path,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "quit",
                label: "Quit",
                shortcut: "Ctrl+Q",
                icon: Some(Icon::Close),
                enabled: true,
                active: false,
                danger: false,
            }),
        ],
        EditorMenuKind::Edit => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "undo",
                label: "Undo",
                shortcut: "Ctrl+Z",
                icon: Some(Icon::Undo),
                enabled: can_undo,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "redo",
                label: "Redo",
                shortcut: "Ctrl+Shift+Z",
                icon: Some(Icon::Redo),
                enabled: can_redo,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "cut-layer",
                label: "Cut",
                shortcut: "Ctrl+X",
                icon: Some(Icon::Crop),
                enabled: has_raster_layer && active_layer.is_some_and(|l| !l.locked),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "copy-layer",
                label: "Copy",
                shortcut: "Ctrl+C",
                icon: Some(Icon::Copy),
                enabled: has_raster_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "copy-merged",
                label: "Copy Merged",
                shortcut: "Ctrl+Shift+C",
                icon: Some(Icon::Duplicate),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "paste",
                label: "Paste",
                shortcut: "Ctrl+V",
                icon: Some(Icon::Paste),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "paste-in-place",
                label: "Paste in Place",
                shortcut: "Ctrl+Shift+V",
                icon: Some(Icon::Paste),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "paste-into",
                label: "Paste Into",
                shortcut: "Ctrl+Alt+Shift+V",
                icon: Some(Icon::Mask),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-fill-dialog",
                label: "Fill…",
                shortcut: "Shift+F5",
                icon: Some(Icon::PaintBucket),
                enabled: has_doc && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-stroke-dialog",
                label: "Stroke…",
                shortcut: "",
                icon: Some(Icon::Shape),
                enabled: has_selection && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-fill-fg",
                label: "Fill Foreground",
                shortcut: "Alt+Backspace",
                icon: Some(Icon::Brush),
                enabled: has_doc && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-fill-bg",
                label: "Fill Background",
                shortcut: "Ctrl+Backspace",
                icon: Some(Icon::Brush),
                enabled: has_doc && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-clear-sel",
                label: "Clear Selection",
                shortcut: "Del",
                icon: Some(Icon::Trash),
                enabled: has_selection && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-free-transform",
                label: "Free Transform",
                shortcut: "Ctrl+T",
                icon: Some(Icon::FreeTransform),
                enabled: can_transform_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "edit-transform-again",
                label: "Transform Again",
                shortcut: "Ctrl+Shift+T",
                icon: Some(Icon::Refresh),
                enabled: can_transform_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Submenu {
                id: "edit-transform-sub",
                label: "Transform",
                icon: Some(Icon::Shape),
                enabled: can_transform_layer,
                items: &edit_transform_sub,
            },
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "settings",
                label: "Preferences…",
                shortcut: "Ctrl+K",
                icon: Some(Icon::Settings),
                enabled: true,
                active: false,
                danger: false,
            }),
        ],
        EditorMenuKind::Image => {
            let cur_bg = doc.and_then(|d| d.canvas_background);
            let bg_vis = doc.map(|d| d.canvas_background_visible).unwrap_or(true);
            vec![
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-crop-tool",
                    label: "Crop Tool",
                    shortcut: "C",
                    icon: Some(Icon::Crop),
                    enabled: has_doc,
                    active: state.active_tool == EditorTool::Crop,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-image-size",
                    label: "Image Size…",
                    shortcut: "Ctrl+Alt+I",
                    icon: Some(Icon::ActualSize),
                    enabled: has_doc,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-canvas-size",
                    label: "Canvas Size…",
                    shortcut: "Ctrl+Alt+C",
                    icon: Some(Icon::Crop),
                    enabled: has_doc,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Submenu {
                    id: "img-rotation-sub",
                    label: "Image Rotation",
                    icon: Some(Icon::Refresh),
                    enabled: has_doc,
                    items: &img_rotation_sub,
                },
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-duplicate",
                    label: "Duplicate…",
                    shortcut: "",
                    icon: Some(Icon::Duplicate),
                    enabled: has_doc,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-bg-transparent",
                    label: "Background: Transparent",
                    shortcut: "",
                    icon: Some(Icon::Grid),
                    enabled: has_doc,
                    active: has_doc && cur_bg.is_none(),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-bg-white",
                    label: "Background: White",
                    shortcut: "",
                    icon: Some(Icon::Grid),
                    enabled: has_doc,
                    active: has_doc && cur_bg == Some([255, 255, 255]),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-bg-black",
                    label: "Background: Black",
                    shortcut: "",
                    icon: Some(Icon::Grid),
                    enabled: has_doc,
                    active: has_doc && cur_bg == Some([0, 0, 0]),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-bg-custom",
                    label: "Background: Custom Color…",
                    shortcut: "",
                    icon: Some(Icon::Settings),
                    enabled: has_doc,
                    active: has_doc
                        && cur_bg.is_some_and(|c| c != [255, 255, 255] && c != [0, 0, 0]),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "img-bg-visible",
                    label: "Show Canvas Background",
                    shortcut: "",
                    icon: Some(Icon::Eye),
                    enabled: has_doc && cur_bg.is_some(),
                    active: has_doc && cur_bg.is_some() && bg_vis,
                    danger: false,
                }),
            ]
        }
        EditorMenuKind::Layer => vec![
            PopupMenuEntry::Submenu {
                id: "layer-new-sub",
                label: "New",
                icon: Some(Icon::Plus),
                enabled: has_doc,
                items: &layer_new_sub,
            },
            PopupMenuEntry::Submenu {
                id: "layer-new-adj-sub",
                label: "New Adjustment Layer",
                icon: Some(Icon::SunContrast),
                enabled: has_doc,
                items: &layer_new_adj_sub,
            },
            PopupMenuEntry::Item(PopupMenuItem {
                id: "dup-layer",
                label: "Duplicate Layer",
                shortcut: "Ctrl+J",
                icon: Some(Icon::Duplicate),
                enabled: active_layer.is_some(),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "rename-layer",
                label: "Rename Layer…",
                shortcut: "F2",
                icon: Some(Icon::Edit),
                enabled: active_layer.is_some(),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "del-layer",
                label: "Delete Layer",
                shortcut: "Del",
                icon: Some(Icon::Trash),
                enabled: layer_count > 1 && active_layer.is_some_and(|l| !l.locked),
                active: false,
                danger: true,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Submenu {
                id: "layer-mask-sub",
                label: "Layer Mask",
                icon: Some(Icon::Mask),
                enabled: active_layer.is_some(),
                items: &layer_mask_sub,
            },
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-clip",
                label: if is_clipped {
                    "Release Clipping Mask"
                } else {
                    "Create Clipping Mask"
                },
                shortcut: "Ctrl+Alt+G",
                icon: Some(Icon::Mask),
                enabled: active_layer.is_some() && (can_down || is_clipped),
                active: is_clipped,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-layer-vis",
                label: "Visible",
                shortcut: "",
                icon: Some(Icon::Eye),
                enabled: active_layer.is_some(),
                active: active_layer.is_some_and(|l| l.visible),
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-layer-lock",
                label: "Lock Layer",
                shortcut: "Ctrl+/",
                icon: Some(Icon::Lock),
                enabled: active_layer.is_some(),
                active: active_layer.is_some_and(|l| l.locked),
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-alpha-lock",
                label: "Lock Transparent Pixels",
                shortcut: "/",
                icon: Some(Icon::Lock),
                enabled: active_layer.is_some(),
                active: active_layer.is_some_and(|l| l.alpha_lock),
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "fit-layer-canvas",
                label: "Fit Layer to Canvas",
                shortcut: "",
                icon: Some(Icon::FitView),
                enabled: has_raster_layer && active_layer.is_some_and(|l| !l.locked),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "rasterize-vector-layer",
                label: "Rasterize Layer",
                shortcut: "",
                icon: Some(Icon::Layers),
                enabled: can_rasterize_layer && active_layer.is_some_and(|l| !l.locked),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Submenu {
                id: "layer-align-sub",
                label: "Align",
                icon: Some(Icon::AlignLeft),
                enabled: can_write_layer,
                items: &layer_align_sub,
            },
            PopupMenuEntry::Submenu {
                id: "layer-distribute-sub",
                label: "Distribute",
                icon: Some(Icon::DistributeH),
                enabled: can_distribute,
                items: &layer_distribute_sub,
            },
            PopupMenuEntry::Separator,
            PopupMenuEntry::Submenu {
                id: "layer-arrange-sub",
                label: "Arrange",
                icon: Some(Icon::Layers),
                enabled: can_up || can_down,
                items: &layer_arrange_sub,
            },
        ],
        EditorMenuKind::Filter => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "flt-all-filters",
                label: "All Filters…",
                shortcut: "",
                icon: Some(Icon::Sliders),
                enabled: can_adjust_pixels,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "flt-last",
                label: "Last Filter",
                shortcut: "Ctrl+F",
                icon: Some(Icon::Redo),
                enabled: can_filter_pixels,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Submenu {
                id: "img-adjustments-sub",
                label: "Adjustments",
                icon: Some(Icon::SunContrast),
                enabled: can_adjust_pixels,
                items: &image_adjustments_sub,
            },
            PopupMenuEntry::Item(PopupMenuItem {
                id: "adj-levels",
                label: "Levels…",
                shortcut: "Ctrl+L",
                icon: Some(Icon::Histogram),
                enabled: can_adjust_pixels,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "auto-tone",
                label: "Auto Tone",
                shortcut: "Ctrl+Shift+L",
                icon: Some(Icon::Sparkles),
                enabled: has_raster_layer && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "auto-contrast",
                label: "Auto Contrast",
                shortcut: "Ctrl+Alt+Shift+L",
                icon: Some(Icon::Sparkles),
                enabled: has_raster_layer && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "auto-color",
                label: "Auto Color",
                shortcut: "Ctrl+Shift+B",
                icon: Some(Icon::Sparkles),
                enabled: has_raster_layer && can_write_layer,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Submenu {
                id: "flt-blur-sub",
                label: "Blur",
                icon: Some(Icon::Blur),
                enabled: can_filter_pixels,
                items: &filter_blur_sub,
            },
            PopupMenuEntry::Submenu {
                id: "flt-sharpen-sub",
                label: "Sharpen",
                icon: Some(Icon::Sharpen),
                enabled: can_filter_pixels,
                items: &filter_sharpen_sub,
            },
            PopupMenuEntry::Submenu {
                id: "flt-noise-sub",
                label: "Noise",
                icon: Some(Icon::Noise),
                enabled: can_filter_pixels,
                items: &filter_noise_sub,
            },
            PopupMenuEntry::Submenu {
                id: "flt-stylize-sub",
                label: "Stylize / Other",
                icon: Some(Icon::Mosaic),
                enabled: can_filter_pixels,
                items: &filter_stylize_sub,
            },
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tool-liquify",
                label: "Liquify…",
                shortcut: "Shift+X",
                icon: Some(Icon::Liquify),
                enabled: has_doc,
                active: state.active_tool == EditorTool::Liquify,
                danger: false,
            }),
        ],
        EditorMenuKind::Path => {
            let is_vector_editable =
                active_layer.is_some_and(|l| l.kind == LayerKind::Vector && !l.locked);
            let item_count = active_layer.map(|l| l.vector_items.len()).unwrap_or(0);
            let has_item = is_vector_editable && item_count >= 1;
            let has_two_items = is_vector_editable && item_count >= 2;
            vec![
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-object-to-path",
                    label: "Object to Path",
                    shortcut: "",
                    icon: Some(Icon::PenTool),
                    enabled: has_item,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-stroke-to-path",
                    label: "Stroke to Path",
                    shortcut: "",
                    icon: Some(Icon::Shape),
                    enabled: has_item,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-union",
                    label: "Union",
                    shortcut: "",
                    icon: None,
                    enabled: has_two_items,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-subtract",
                    label: "Subtract (Difference)",
                    shortcut: "",
                    icon: None,
                    enabled: has_two_items,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-intersect",
                    label: "Intersect",
                    shortcut: "",
                    icon: None,
                    enabled: has_two_items,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-exclude",
                    label: "Exclude (XOR)",
                    shortcut: "",
                    icon: None,
                    enabled: has_two_items,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-divide",
                    label: "Divide",
                    shortcut: "",
                    icon: None,
                    enabled: has_two_items,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-blend-5",
                    label: "Blend Paths (5 Steps)",
                    shortcut: "",
                    icon: Some(Icon::Gradient),
                    enabled: has_two_items,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-reverse",
                    label: "Reverse Path",
                    shortcut: "",
                    icon: Some(Icon::Refresh),
                    enabled: has_item,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-simplify",
                    label: "Simplify Path",
                    shortcut: "",
                    icon: None,
                    enabled: has_item,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-to-selection",
                    label: "Path to Selection",
                    shortcut: "",
                    icon: Some(Icon::SelectRect),
                    enabled: has_item,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "path-stroke-brush",
                    label: "Stroke Path with Brush",
                    shortcut: "",
                    icon: Some(Icon::Brush),
                    enabled: has_item,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Separator,
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-delete",
                    label: "Delete Selected Node(s)",
                    shortcut: "Del",
                    icon: Some(Icon::Trash),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-delete-segment",
                    label: "Delete Segment Between Nodes",
                    shortcut: "",
                    icon: Some(Icon::Trash),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-add",
                    label: "Add Midpoint Node",
                    shortcut: "",
                    icon: Some(Icon::Plus),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-corner",
                    label: "Convert Node to Corner",
                    shortcut: "",
                    icon: Some(Icon::DirectSelect),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-smooth",
                    label: "Convert Node to Smooth",
                    shortcut: "",
                    icon: Some(Icon::Curves),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-round",
                    label: "Round Corner Node(s)",
                    shortcut: "",
                    icon: Some(Icon::Shape),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-join",
                    label: "Join Selected Nodes",
                    shortcut: "",
                    icon: Some(Icon::PenTool),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "node-break",
                    label: "Break Path at Node",
                    shortcut: "",
                    icon: Some(Icon::Crop),
                    enabled: is_vector_editable,
                    active: false,
                    danger: false,
                }),
            ]
        }
        EditorMenuKind::Select => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-all",
                label: "All",
                shortcut: "Ctrl+A",
                icon: Some(Icon::SelectRect),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-deselect",
                label: "Deselect",
                shortcut: "Ctrl+D",
                icon: Some(Icon::Close),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-reselect",
                label: "Reselect",
                shortcut: "Ctrl+Shift+D",
                icon: Some(Icon::Refresh),
                enabled: can_reselect,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-inverse",
                label: "Inverse",
                shortcut: "Ctrl+Shift+I",
                icon: Some(Icon::SwapColors),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tool-object-select",
                label: "Select",
                shortcut: "V",
                icon: Some(Icon::ObjectSelect),
                enabled: has_doc,
                active: state.active_tool == EditorTool::ObjectSelect,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "tool-path-select",
                label: "Path Select",
                shortcut: "P / Shift+P",
                icon: Some(Icon::DirectSelect),
                enabled: has_doc,
                active: state.active_tool == EditorTool::PathSelect,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "obj-select-all",
                label: "Select All Objects",
                shortcut: "Ctrl+Shift+A",
                icon: Some(Icon::SelectRect),
                enabled: has_doc && state.active_tool == EditorTool::ObjectSelect,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "obj-deselect",
                label: "Deselect Objects",
                shortcut: "Esc",
                icon: Some(Icon::Close),
                enabled: has_doc && state.active_tool == EditorTool::ObjectSelect,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "node-select-all",
                label: "Select All Nodes",
                shortcut: "",
                icon: Some(Icon::DirectSelect),
                enabled: has_doc && state.active_tool == EditorTool::PathSelect,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "node-deselect",
                label: "Deselect Nodes",
                shortcut: "Esc",
                icon: Some(Icon::Close),
                enabled: has_doc && state.active_tool == EditorTool::PathSelect,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-feather",
                label: "Feather…",
                shortcut: "Shift+F6",
                icon: Some(Icon::Sliders),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-expand",
                label: "Modify: Expand…",
                shortcut: "",
                icon: Some(Icon::Plus),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-contract",
                label: "Modify: Contract…",
                shortcut: "",
                icon: Some(Icon::Sliders),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-transform",
                label: "Transform Selection",
                shortcut: "",
                icon: Some(Icon::FreeTransform),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-show-edges",
                label: "Show Selection Edges",
                shortcut: "Ctrl+H",
                icon: Some(Icon::Eye),
                enabled: has_doc,
                active: state.show_selection_edges,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-quick-mask",
                label: "Edit in Quick Mask Mode",
                shortcut: "Q",
                icon: Some(Icon::Mask),
                enabled: has_doc,
                active: state.quick_mask_mode,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-crop",
                label: "Crop to Selection",
                shortcut: "",
                icon: Some(Icon::Crop),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-add-mask",
                label: "Add Layer Mask from Selection",
                shortcut: "",
                icon: Some(Icon::Mask),
                enabled: has_selection && active_layer.is_some(),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-save",
                label: "Save Selection…",
                shortcut: "",
                icon: Some(Icon::Save),
                enabled: has_selection,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "sel-load",
                label: "Load Selection…",
                shortcut: "",
                icon: Some(Icon::OpenFile),
                enabled: has_doc
                    && (doc.is_some_and(|d| !d.saved_selections.is_empty())
                        || active_layer.is_some()),
                active: false,
                danger: false,
            }),
        ],
        EditorMenuKind::View => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "zoom-in",
                label: "Zoom In",
                shortcut: "Ctrl++",
                icon: Some(Icon::ZoomIn),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "zoom-out",
                label: "Zoom Out",
                shortcut: "Ctrl+-",
                icon: Some(Icon::ZoomOut),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "zoom-fit",
                label: "Fit to View",
                shortcut: "Ctrl+0",
                icon: Some(Icon::FitView),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "zoom-100",
                label: "Actual Size (100%)",
                shortcut: "Ctrl+1",
                icon: Some(Icon::ActualSize),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-rulers",
                label: "Show Rulers",
                shortcut: "Ctrl+R",
                icon: Some(Icon::Ruler),
                enabled: true,
                active: state.show_rulers,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-guides",
                label: "Show Guides",
                shortcut: "Ctrl+;",
                icon: Some(Icon::Guides),
                enabled: true,
                active: state.show_guides,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-lock-guides",
                label: "Lock Guides",
                shortcut: "Ctrl+Alt+;",
                icon: Some(Icon::Lock),
                enabled: true,
                active: state.guides_locked,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "new-guide",
                label: "New Guide…",
                shortcut: "",
                icon: Some(Icon::Plus),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "clear-guides",
                label: "Clear All Guides",
                shortcut: "",
                icon: Some(Icon::Trash),
                enabled: doc.map(|d| !d.guides.is_empty()).unwrap_or(false),
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-grid",
                label: "Show Grid",
                shortcut: "Ctrl+'",
                icon: Some(Icon::Grid),
                enabled: true,
                active: state.show_grid,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "grid-options",
                label: "Grid Options…",
                shortcut: "",
                icon: Some(Icon::Settings),
                enabled: true,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-snap",
                label: "Snap",
                shortcut: "Ctrl+Shift+;",
                icon: Some(Icon::Magnet),
                enabled: true,
                active: state.snap_enabled,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "snap-grid",
                label: "Snap to Grid",
                shortcut: "",
                icon: Some(Icon::Grid),
                enabled: state.snap_enabled,
                active: state.snap_enabled && state.snap_to_grid,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "snap-guides",
                label: "Snap to Guides",
                shortcut: "",
                icon: Some(Icon::Guides),
                enabled: state.snap_enabled,
                active: state.snap_enabled && state.snap_to_guides,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "snap-canvas",
                label: "Snap to Canvas & Center",
                shortcut: "",
                icon: Some(Icon::FitView),
                enabled: state.snap_enabled,
                active: state.snap_enabled && state.snap_to_canvas,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "snap-layers",
                label: "Snap to Layers",
                shortcut: "",
                icon: Some(Icon::Layers),
                enabled: state.snap_enabled,
                active: state.snap_enabled && state.snap_to_layers,
                danger: false,
            }),
        ],
        EditorMenuKind::Tools => {
            let mut items = vec![
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "flt-all-filters",
                    label: "All Filters & Adjustments…",
                    shortcut: "",
                    icon: Some(Icon::Sliders),
                    enabled: can_adjust_pixels,
                    active: false,
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "tool-liquify",
                    label: "Liquify…",
                    shortcut: "Shift+X",
                    icon: Some(Icon::Liquify),
                    enabled: has_doc,
                    active: state.active_tool == EditorTool::Liquify,
                    danger: false,
                }),
            ];
            if !plugin_panel_entries.is_empty() {
                items.push(PopupMenuEntry::Separator);
                for (pid, title, is_panel_open) in &plugin_panel_entries {
                    items.push(PopupMenuEntry::Item(PopupMenuItem {
                        id: pid.as_str(),
                        label: title,
                        shortcut: "",
                        icon: Some(Icon::Sparkles),
                        enabled: true,
                        active: *is_panel_open,
                        danger: false,
                    }));
                }
            }
            items.push(PopupMenuEntry::Separator);
            items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "open-plugin-settings",
                label: "Manage Plugins…",
                shortcut: "",
                icon: Some(Icon::Settings),
                enabled: true,
                active: false,
                danger: false,
            }));
            items
        }
        EditorMenuKind::Window => {
            let mut items = vec![
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-tool-options",
                    label: "Tool Options",
                    shortcut: "",
                    icon: Some(Icon::Sliders),
                    enabled: true,
                    active: prefs.is_panel_open("tool_options"),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-properties",
                    label: "Properties",
                    shortcut: "",
                    icon: Some(Icon::Info),
                    enabled: true,
                    active: prefs.is_panel_open("properties"),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-align",
                    label: "Align",
                    shortcut: "",
                    icon: Some(Icon::AlignLeft),
                    enabled: true,
                    active: prefs.is_panel_open("align"),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-color",
                    label: "Color",
                    shortcut: "",
                    icon: Some(Icon::ColorTune),
                    enabled: true,
                    active: prefs.is_panel_open("color"),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-adjustments",
                    label: "Adjustments",
                    shortcut: "",
                    icon: Some(Icon::SunContrast),
                    enabled: true,
                    active: prefs.is_panel_open("adjustments"),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-layers",
                    label: "Layers",
                    shortcut: "F7",
                    icon: Some(Icon::Layers),
                    enabled: true,
                    active: prefs.is_panel_open("layers"),
                    danger: false,
                }),
                PopupMenuEntry::Item(PopupMenuItem {
                    id: "panel-history",
                    label: "History",
                    shortcut: "",
                    icon: Some(Icon::History),
                    enabled: true,
                    active: prefs.is_panel_open("history"),
                    danger: false,
                }),
            ];
            if !plugin_panel_entries.is_empty() {
                items.push(PopupMenuEntry::Separator);
                for (pid, title, is_panel_open) in &plugin_panel_entries {
                    items.push(PopupMenuEntry::Item(PopupMenuItem {
                        id: pid.as_str(),
                        label: title,
                        shortcut: "",
                        icon: Some(Icon::Sparkles),
                        enabled: true,
                        active: *is_panel_open,
                        danger: false,
                    }));
                }
            }
            items.push(PopupMenuEntry::Separator);
            items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "tool-rail-columns",
                label: "Tools: 2 Columns",
                shortcut: "",
                icon: None,
                enabled: true,
                active: prefs.tool_rail_two_columns,
                danger: false,
            }));
            items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "toggle-fullscreen",
                label: "Fullscreen",
                shortcut: "F11",
                icon: Some(Icon::Fullscreen),
                enabled: true,
                active: false,
                danger: false,
            }));
            items.push(PopupMenuEntry::Separator);
            items.push(PopupMenuEntry::Item(PopupMenuItem {
                id: "reset-layout",
                label: "Reset Workspace",
                shortcut: "",
                icon: Some(Icon::Refresh),
                enabled: true,
                active: false,
                danger: false,
            }));
            items
        }
        EditorMenuKind::Help => vec![PopupMenuEntry::Item(PopupMenuItem {
            id: "about",
            label: "Photon Editor (Phase 9 Foundation)",
            shortcut: "",
            icon: Some(Icon::Info),
            enabled: true,
            active: false,
            danger: false,
        })],
        EditorMenuKind::Appearance => Vec::new(),
    };

    let out = popup_menu_with_options(
        ctx,
        "editor_desktop_menu",
        pos,
        &entries,
        &mut is_open,
        PopupMenuOptions {
            trigger_rect: Some(trigger_rect),
            trailing_check: matches!(
                kind,
                EditorMenuKind::Image
                    | EditorMenuKind::Layer
                    | EditorMenuKind::Path
                    | EditorMenuKind::Select
                    | EditorMenuKind::Tools
                    | EditorMenuKind::View
                    | EditorMenuKind::Window
            ),
            stay_open_ids: &[],
        },
    );

    if let Some(id) = out.clicked_id.as_deref() {
        match id {
            "new-doc" => intents.push(EditorUiIntent::OpenNewDocModal),
            "new-from-clip" => intents.push(EditorUiIntent::NewDocumentFromClipboardRequested),
            "open-file" => intents.push(EditorUiIntent::OpenFileDialog),
            "import-layer" => intents.push(EditorUiIntent::ImportLayerDialog),
            "close-doc" => {
                if let Some(d) = doc {
                    intents.push(EditorUiIntent::RequestCloseDocument { doc_id: d.id });
                }
            }
            "close-all" => intents.push(EditorUiIntent::RequestCloseAllDocuments),
            "save" => intents.push(EditorUiIntent::SaveDialog),
            "save-as" => intents.push(EditorUiIntent::SaveAsDialog),
            "rename-tab" => {
                if let Some(d) = doc {
                    intents.push(EditorUiIntent::StartRenameTab {
                        doc_id: d.id,
                        current_title: d.title.clone(),
                    });
                }
            }
            "rename-file" => {
                if let Some(d) = doc
                    && let Some(p) = d.save_path.as_deref().or(d.path.as_deref())
                {
                    let current_name = std::path::Path::new(p)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_owned();
                    intents.push(EditorUiIntent::StartRenameFile {
                        doc_id: d.id,
                        current_name,
                    });
                }
            }
            "export" => intents.push(EditorUiIntent::ExportDialog),
            "open-viewer" => intents.push(EditorUiIntent::OpenInViewerRequested),
            "reveal-manager" => intents.push(EditorUiIntent::RevealInManagerRequested),
            "quit" => intents.push(EditorUiIntent::QuitApp),
            "undo" => intents.push(EditorUiIntent::Command(EditorCommand::Undo)),
            "redo" => intents.push(EditorUiIntent::Command(EditorCommand::Redo)),
            "copy-layer" => intents.push(EditorUiIntent::CopyLayerRequested),
            "copy-merged" => intents.push(EditorUiIntent::CopyMergedRequested),
            "cut-layer" => intents.push(EditorUiIntent::CutLayerRequested),
            "paste" => intents.push(EditorUiIntent::PasteClipboardRequested { at_doc_pos: None }),
            "paste-in-place" => intents.push(EditorUiIntent::PasteClipboardRequested {
                at_doc_pos: Some([0, 0]),
            }),
            "paste-into" => intents.push(EditorUiIntent::PasteIntoSelectionRequested),
            "settings" => intents.push(EditorUiIntent::OpenSettingsDialog),
            "img-crop-tool" => {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::Crop,
                }))
            }
            "img-image-size" => intents.push(EditorUiIntent::OpenImageSizeModal),
            "img-canvas-size" => intents.push(EditorUiIntent::OpenCanvasSizeModal),
            "img-duplicate" => intents.push(EditorUiIntent::DuplicateDocumentRequested {
                doc_id: doc.map(|d| d.id),
            }),
            "img-bg-transparent" => intents.push(EditorUiIntent::Command(
                EditorCommand::SetCanvasBackground {
                    color: None,
                    visible: true,
                },
            )),
            "img-bg-white" => intents.push(EditorUiIntent::Command(
                EditorCommand::SetCanvasBackground {
                    color: Some([255, 255, 255]),
                    visible: true,
                },
            )),
            "img-bg-black" => intents.push(EditorUiIntent::Command(
                EditorCommand::SetCanvasBackground {
                    color: Some([0, 0, 0]),
                    visible: true,
                },
            )),
            "img-bg-custom" => intents.push(EditorUiIntent::OpenColorPicker(
                ColorPickerTarget::CanvasBackground,
            )),
            "img-bg-visible" => {
                if let Some(d) = doc {
                    intents.push(EditorUiIntent::Command(
                        EditorCommand::SetCanvasBackground {
                            color: d.canvas_background,
                            visible: !d.canvas_background_visible,
                        },
                    ));
                }
            }
            "new-layer-dialog" => intents.push(EditorUiIntent::OpenNewLayerModal),
            "add-layer" => intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                name: None,
            })),
            "add-vector-layer" => {
                intents.push(EditorUiIntent::Command(EditorCommand::AddVectorLayer {
                    name: None,
                }))
            }
            "add-layer-group" => {
                intents.push(EditorUiIntent::Command(EditorCommand::AddLayerGroup {
                    name: None,
                    member_ids: doc
                        .map(|d| d.selected_layer_ids.clone())
                        .unwrap_or_default(),
                }))
            }
            "rasterize-vector-layer" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::RasterizeLayer {
                        layer_id: l.id,
                    }));
                }
            }
            "edit-free-transform" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Free,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "edit-transform-again" => intents.push(EditorUiIntent::TransformAgainRequested),
            "xform-scale" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Scale,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "xform-rotate" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Rotate,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "xform-skew" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Skew,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "xform-distort" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Distort,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "xform-perspective" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Perspective,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "xform-warp" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Warp,
                target: TransformTargetKind::ActiveLayerOrSelection,
            }),
            "xform-rot-180" => intents.push(EditorUiIntent::Command(
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::Rotate180,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            )),
            "xform-rot-90cw" => intents.push(EditorUiIntent::Command(
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::Rotate90Cw,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            )),
            "xform-rot-90ccw" => intents.push(EditorUiIntent::Command(
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::Rotate90Ccw,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            )),
            "xform-flip-h" => intents.push(EditorUiIntent::Command(
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::FlipHorizontal,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            )),
            "xform-flip-v" => intents.push(EditorUiIntent::Command(
                EditorCommand::QuickTransformLayer {
                    kind: QuickTransformKind::FlipVertical,
                    target: TransformTargetKind::ActiveLayerOrSelection,
                },
            )),
            "img-rot-180" => intents.push(EditorUiIntent::Command(
                EditorCommand::RotateImageDocument {
                    kind: QuickTransformKind::Rotate180,
                },
            )),
            "img-rot-90cw" => intents.push(EditorUiIntent::Command(
                EditorCommand::RotateImageDocument {
                    kind: QuickTransformKind::Rotate90Cw,
                },
            )),
            "img-rot-90ccw" => intents.push(EditorUiIntent::Command(
                EditorCommand::RotateImageDocument {
                    kind: QuickTransformKind::Rotate90Ccw,
                },
            )),
            "img-flip-h" => intents.push(EditorUiIntent::Command(
                EditorCommand::RotateImageDocument {
                    kind: QuickTransformKind::FlipHorizontal,
                },
            )),
            "img-flip-v" => intents.push(EditorUiIntent::Command(
                EditorCommand::RotateImageDocument {
                    kind: QuickTransformKind::FlipVertical,
                },
            )),
            "sel-transform" => intents.push(EditorUiIntent::BeginFreeTransform {
                mode: TransformMode::Free,
                target: TransformTargetKind::SelectionOnly,
            }),
            "dup-layer" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::DuplicateLayer {
                        layer_id: l.id,
                    }));
                }
            }
            "rename-layer" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::StartRenameLayer(l.id, l.name.clone()));
                }
            }
            "toggle-layer-vis" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerVisibility {
                        layer_id: l.id,
                        visible: !l.visible,
                    }));
                }
            }
            "toggle-layer-lock" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerLocked {
                        layer_id: l.id,
                        locked: !l.locked,
                    }));
                }
            }
            "toggle-alpha-lock" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerAlphaLock {
                        layer_id: l.id,
                        alpha_lock: !l.alpha_lock,
                    }));
                }
            }
            "toggle-clip" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerClipped {
                        layer_id: l.id,
                        clipped: !l.clipped_to_below,
                    }));
                }
            }
            "mask-reveal-all" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddLayerMask {
                        layer_id: l.id,
                        mode: LayerMaskMode::RevealAll,
                    }));
                }
            }
            "mask-hide-all" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddLayerMask {
                        layer_id: l.id,
                        mode: LayerMaskMode::HideAll,
                    }));
                }
            }
            "mask-reveal-sel" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddLayerMask {
                        layer_id: l.id,
                        mode: LayerMaskMode::RevealSelection,
                    }));
                }
            }
            "mask-hide-sel" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::AddLayerMask {
                        layer_id: l.id,
                        mode: LayerMaskMode::HideSelection,
                    }));
                }
            }
            "mask-delete" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::RemoveLayerMask {
                        layer_id: l.id,
                    }));
                }
            }
            "mask-apply" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::ApplyLayerMask {
                        layer_id: l.id,
                    }));
                }
            }
            "mask-toggle-enable" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(
                        EditorCommand::SetLayerMaskEnabled {
                            layer_id: l.id,
                            enabled: !l.mask_enabled,
                        },
                    ));
                }
            }
            "mask-toggle-link" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::SetLayerMaskLinked {
                        layer_id: l.id,
                        linked: !l.mask_linked,
                    }));
                }
            }
            "mask-invert" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::InvertLayerMask {
                        layer_id: l.id,
                    }));
                }
            }
            "fit-layer-canvas" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::FitLayerToCanvas {
                        layer_id: l.id,
                    }));
                }
            }
            "arrange-front" => {
                if let Some(d) = doc
                    && let Some(l) = active_layer
                    && d.layers.len() > 1
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id: l.id,
                        new_index: d.layers.len() - 1,
                    }));
                }
            }
            "arrange-forward" => {
                if let Some(d) = doc
                    && let Some(l) = active_layer
                    && let Some(pos) = d.layers.iter().position(|x| x.id == l.id)
                    && pos + 1 < d.layers.len()
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id: l.id,
                        new_index: pos + 1,
                    }));
                }
            }
            "arrange-backward" => {
                if let Some(d) = doc
                    && let Some(l) = active_layer
                    && let Some(pos) = d.layers.iter().position(|x| x.id == l.id)
                    && pos > 0
                {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id: l.id,
                        new_index: pos - 1,
                    }));
                }
            }
            "arrange-back" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::ReorderLayer {
                        layer_id: l.id,
                        new_index: 0,
                    }));
                }
            }
            "del-layer" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::DeleteLayer {
                        layer_id: l.id,
                    }));
                }
            }
            "edit-fill-dialog" => {
                intents.push(EditorUiIntent::OpenFillSelectionModal);
            }
            "edit-stroke-dialog" => {
                intents.push(EditorUiIntent::OpenStrokeSelectionModal);
            }
            "edit-fill-fg" => {
                let c = state.fg_color;
                intents.push(EditorUiIntent::Command(EditorCommand::FillSelection {
                    rgba: [c[0], c[1], c[2], 255],
                }));
            }
            "edit-fill-bg" => {
                let c = state.bg_color;
                intents.push(EditorUiIntent::Command(EditorCommand::FillSelection {
                    rgba: [c[0], c[1], c[2], 255],
                }));
            }
            "edit-clear-sel" => {
                intents.push(EditorUiIntent::Command(EditorCommand::ClearSelectionPixels));
            }
            "layer-via-copy" => {
                intents.push(EditorUiIntent::Command(EditorCommand::LayerViaCopy));
            }
            "layer-via-cut" => {
                intents.push(EditorUiIntent::Command(EditorCommand::LayerViaCut));
            }
            "sel-all" => {
                intents.push(EditorUiIntent::Command(EditorCommand::SelectAll));
            }
            "sel-deselect" => {
                intents.push(EditorUiIntent::Command(EditorCommand::Deselect));
            }
            "sel-reselect" => {
                intents.push(EditorUiIntent::Command(EditorCommand::Reselect));
            }
            "sel-inverse" => {
                intents.push(EditorUiIntent::Command(EditorCommand::InvertSelection));
            }
            "sel-feather" => {
                intents.push(EditorUiIntent::OpenFeatherSelectionModal);
            }
            "sel-expand" => {
                intents.push(EditorUiIntent::OpenExpandSelectionModal);
            }
            "sel-contract" => {
                intents.push(EditorUiIntent::OpenContractSelectionModal);
            }
            "sel-show-edges" => {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleSelectionEdges));
            }
            "sel-quick-mask" => {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleQuickMask));
            }
            "sel-crop" => {
                intents.push(EditorUiIntent::Command(EditorCommand::CropToSelection));
            }
            "sel-add-mask" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(
                        EditorCommand::AddMaskFromSelection { layer_id: l.id },
                    ));
                }
            }
            "sel-save" => {
                intents.push(EditorUiIntent::OpenSaveSelectionModal);
            }
            "sel-load" => {
                intents.push(EditorUiIntent::OpenLoadSelectionModal);
            }
            "toggle-fullscreen" => intents.push(EditorUiIntent::ToggleFullscreen),
            "zoom-in" => intents.push(EditorUiIntent::ZoomIn),
            "zoom-out" => intents.push(EditorUiIntent::ZoomOut),
            "zoom-fit" => intents.push(EditorUiIntent::ZoomFit),
            "zoom-100" => intents.push(EditorUiIntent::ZoomActualSize),
            "toggle-rulers" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleRulers)),
            "toggle-guides" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleGuides)),
            "toggle-lock-guides" => {
                intents.push(EditorUiIntent::Command(EditorCommand::ToggleLockGuides))
            }
            "new-guide" => intents.push(EditorUiIntent::OpenNewGuideModal),
            "clear-guides" => intents.push(EditorUiIntent::Command(EditorCommand::ClearGuides)),
            "toggle-grid" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleGrid)),
            "grid-options" => intents.push(EditorUiIntent::OpenGridOptionsModal),
            "toggle-snap" => intents.push(EditorUiIntent::Command(EditorCommand::ToggleSnap)),
            "snap-grid" => intents.push(EditorUiIntent::Command(EditorCommand::SetSnapOptions {
                enabled: state.snap_enabled,
                to_grid: !state.snap_to_grid,
                to_guides: state.snap_to_guides,
                to_canvas: state.snap_to_canvas,
                to_layers: state.snap_to_layers,
                tolerance_pt: state.snap_tolerance_pt,
            })),
            "snap-guides" => intents.push(EditorUiIntent::Command(EditorCommand::SetSnapOptions {
                enabled: state.snap_enabled,
                to_grid: state.snap_to_grid,
                to_guides: !state.snap_to_guides,
                to_canvas: state.snap_to_canvas,
                to_layers: state.snap_to_layers,
                tolerance_pt: state.snap_tolerance_pt,
            })),
            "snap-canvas" => intents.push(EditorUiIntent::Command(EditorCommand::SetSnapOptions {
                enabled: state.snap_enabled,
                to_grid: state.snap_to_grid,
                to_guides: state.snap_to_guides,
                to_canvas: !state.snap_to_canvas,
                to_layers: state.snap_to_layers,
                tolerance_pt: state.snap_tolerance_pt,
            })),
            "snap-layers" => intents.push(EditorUiIntent::Command(EditorCommand::SetSnapOptions {
                enabled: state.snap_enabled,
                to_grid: state.snap_to_grid,
                to_guides: state.snap_to_guides,
                to_canvas: state.snap_to_canvas,
                to_layers: !state.snap_to_layers,
                tolerance_pt: state.snap_tolerance_pt,
            })),
            "panel-tool-options" => {
                prefs.set_panel_open("tool_options", !prefs.is_panel_open("tool_options"))
            }
            "panel-properties" => {
                prefs.set_panel_open("properties", !prefs.is_panel_open("properties"))
            }
            "panel-align" => prefs.set_panel_open("align", !prefs.is_panel_open("align")),
            "panel-color" => prefs.set_panel_open("color", !prefs.is_panel_open("color")),
            "panel-adjustments" => {
                prefs.set_panel_open("adjustments", !prefs.is_panel_open("adjustments"))
            }
            "panel-layers" => prefs.set_panel_open("layers", !prefs.is_panel_open("layers")),
            "panel-history" => prefs.set_panel_open("history", !prefs.is_panel_open("history")),
            "open-plugin-settings" => intents.push(EditorUiIntent::OpenPluginSettings),
            "tool-object-select" => {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::ObjectSelect,
                }))
            }
            "tool-path-select" => {
                intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                    tool: EditorTool::PathSelect,
                }))
            }
            "tool-liquify" => intents.push(EditorUiIntent::Command(EditorCommand::SetActiveTool {
                tool: EditorTool::Liquify,
            })),
            "path-object-to-path" => intents.push(EditorUiIntent::PathObjectToPathRequested),
            "path-stroke-to-path" => intents.push(EditorUiIntent::PathStrokeToPathRequested),
            "path-union" => {
                intents.push(EditorUiIntent::PathBooleanRequested(PathBooleanOp::Union))
            }
            "path-subtract" => intents.push(EditorUiIntent::PathBooleanRequested(
                PathBooleanOp::Subtract,
            )),
            "path-intersect" => intents.push(EditorUiIntent::PathBooleanRequested(
                PathBooleanOp::Intersect,
            )),
            "path-exclude" => {
                intents.push(EditorUiIntent::PathBooleanRequested(PathBooleanOp::Exclude))
            }
            "path-divide" => {
                intents.push(EditorUiIntent::PathBooleanRequested(PathBooleanOp::Divide))
            }
            "path-blend-5" => intents.push(EditorUiIntent::PathBlendRequested(5)),
            "path-reverse" => intents.push(EditorUiIntent::PathReverseRequested),
            "path-simplify" => intents.push(EditorUiIntent::PathSimplifyRequested),
            "path-to-selection" => intents.push(EditorUiIntent::PathToSelectionRequested),
            "path-stroke-brush" => intents.push(EditorUiIntent::PathStrokeWithBrushRequested),
            "obj-select-all" => intents.push(EditorUiIntent::SelectAllObjects),
            "obj-deselect" => intents.push(EditorUiIntent::DeselectObjects),
            "node-select-all" => intents.push(EditorUiIntent::SelectAllPathNodes),
            "node-deselect" => intents.push(EditorUiIntent::DeselectPathNodes),
            "node-delete" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Delete,
            )),
            "node-delete-segment" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::DeleteSegment,
            )),
            "node-add" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::AddMidpoint,
            )),
            "node-corner" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::ToCorner,
            )),
            "node-smooth" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::ToSmooth,
            )),
            "node-round" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::RoundCorner { radius_px: 12.0 },
            )),
            "node-join" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Join,
            )),
            "node-break" => intents.push(EditorUiIntent::PathNodeOpRequested(
                editor_protocol::PathNodeOp::Break,
            )),
            "tool-rail-columns" => prefs.tool_rail_two_columns = !prefs.tool_rail_two_columns,
            "reset-layout" => intents.push(EditorUiIntent::ResetPanelLayout),
            "about" => intents.push(EditorUiIntent::Notice(format!(
                "Photon Editor v{}",
                env!("CARGO_PKG_VERSION")
            ))),
            "add-text-layer" => {
                let spec = TextLayerSpec {
                    color: state.fg_color,
                    ..Default::default()
                };
                intents.push(EditorUiIntent::AddTextLayer { name: None, spec });
            }
            "auto-tone" => {
                intents.push(EditorUiIntent::ApplyAutoAdjustment(
                    AutoAdjustmentKind::AutoTone,
                ));
            }
            "auto-contrast" => {
                intents.push(EditorUiIntent::ApplyAutoAdjustment(
                    AutoAdjustmentKind::AutoContrast,
                ));
            }
            "auto-color" => {
                intents.push(EditorUiIntent::ApplyAutoAdjustment(
                    AutoAdjustmentKind::AutoColor,
                ));
            }
            "adj-bc" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::BrightnessContrast {
                    brightness: 0.0,
                    contrast: 0.0,
                    use_legacy: false,
                },
            )),
            "adj-exposure" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::Exposure {
                    exposure: 0.0,
                    offset: 0.0,
                    gamma: 1.0,
                },
            )),
            "adj-levels" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::default_levels(),
            )),
            "adj-curves" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::default_curves(),
            )),
            "adj-hsl" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::HueSaturation {
                    hue: 0.0,
                    saturation: 0.0,
                    lightness: 0.0,
                    colorize: false,
                },
            )),
            "adj-color-balance" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::ColorBalance {
                    shadows: [0.0; 3],
                    midtones: [0.0; 3],
                    highlights: [0.0; 3],
                    preserve_luminosity: true,
                },
            )),
            "adj-vibrance" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::Vibrance {
                    vibrance: 0.0,
                    saturation: 0.0,
                },
            )),
            "adj-bw" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::default_black_and_white(),
            )),
            "adj-invert" => {
                intents.push(EditorUiIntent::ApplyColorAdjustment(AdjustmentSpec::Invert));
            }
            "adj-desaturate" => {
                intents.push(EditorUiIntent::ApplyColorAdjustment(
                    AdjustmentSpec::Desaturate,
                ));
            }
            "adj-threshold" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::Threshold { level: 128 },
            )),
            "adj-posterize" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::Posterize { levels: 4 },
            )),
            "new-adj-all" | "new-adj-bc" => intents.push(
                EditorUiIntent::OpenNewAdjustmentLayerDialog(AdjustmentSpec::BrightnessContrast {
                    brightness: 0.0,
                    contrast: 0.0,
                    use_legacy: false,
                }),
            ),
            "new-adj-exposure" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::Exposure {
                    exposure: 0.0,
                    offset: 0.0,
                    gamma: 1.0,
                },
            )),
            "new-adj-curves" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::default_curves(),
            )),
            "new-adj-levels" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::default_levels(),
            )),
            "new-adj-hsl" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::HueSaturation {
                    hue: 0.0,
                    saturation: 0.0,
                    lightness: 0.0,
                    colorize: false,
                },
            )),
            "new-adj-cb" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::ColorBalance {
                    shadows: [0.0; 3],
                    midtones: [0.0; 3],
                    highlights: [0.0; 3],
                    preserve_luminosity: true,
                },
            )),
            "new-adj-vibrance" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::Vibrance {
                    vibrance: 0.0,
                    saturation: 0.0,
                },
            )),
            "new-adj-bw" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::default_black_and_white(),
            )),
            "new-adj-invert" => intents.push(EditorUiIntent::AddAdjustmentLayer {
                name: None,
                spec: AdjustmentSpec::Invert,
            }),
            "new-adj-desaturate" => intents.push(EditorUiIntent::AddAdjustmentLayer {
                name: None,
                spec: AdjustmentSpec::Desaturate,
            }),
            "new-adj-threshold" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::Threshold { level: 128 },
            )),
            "new-adj-posterize" => intents.push(EditorUiIntent::OpenNewAdjustmentLayerDialog(
                AdjustmentSpec::Posterize { levels: 4 },
            )),
            "align-left" => intents.push(EditorUiIntent::AlignLayers {
                kind: AlignKind::Left,
                reference: AlignReference::Auto,
            }),
            "align-center-x" => intents.push(EditorUiIntent::AlignLayers {
                kind: AlignKind::CenterX,
                reference: AlignReference::Auto,
            }),
            "align-right" => intents.push(EditorUiIntent::AlignLayers {
                kind: AlignKind::Right,
                reference: AlignReference::Auto,
            }),
            "align-top" => intents.push(EditorUiIntent::AlignLayers {
                kind: AlignKind::Top,
                reference: AlignReference::Auto,
            }),
            "align-center-y" => intents.push(EditorUiIntent::AlignLayers {
                kind: AlignKind::CenterY,
                reference: AlignReference::Auto,
            }),
            "align-bottom" => intents.push(EditorUiIntent::AlignLayers {
                kind: AlignKind::Bottom,
                reference: AlignReference::Auto,
            }),
            "dist-spacing-h" => intents.push(EditorUiIntent::DistributeLayerSpacing {
                axis: AlignAxis::Horizontal,
                gap_px: None,
            }),
            "dist-spacing-v" => intents.push(EditorUiIntent::DistributeLayerSpacing {
                axis: AlignAxis::Vertical,
                gap_px: None,
            }),
            "dist-center-x" => intents.push(EditorUiIntent::DistributeLayers {
                kind: DistributeKind::CenterX,
                reference: AlignReference::Auto,
            }),
            "dist-center-y" => intents.push(EditorUiIntent::DistributeLayers {
                kind: DistributeKind::CenterY,
                reference: AlignReference::Auto,
            }),
            "flt-all-filters" => intents.push(EditorUiIntent::OpenAdjustmentDialog(
                AdjustmentSpec::BrightnessContrast {
                    brightness: 0.0,
                    contrast: 0.0,
                    use_legacy: false,
                },
            )),
            "flt-last" => intents.push(EditorUiIntent::RepeatLastFilter),
            "flt-gaussian-blur" => {
                intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::GaussianBlur {
                    radius: 4.0,
                }))
            }
            "flt-box-blur" => intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::BoxBlur {
                radius: 4,
            })),
            "flt-motion-blur" => {
                intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::MotionBlur {
                    angle_deg: 0.0,
                    distance: 16.0,
                }))
            }
            "flt-unsharp-mask" => {
                intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::UnsharpMask {
                    amount: 100.0,
                    radius: 2.0,
                    threshold: 0,
                }))
            }
            "flt-sharpen" => intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::Sharpen {
                strength: 1.0,
            })),
            "flt-high-pass" => {
                intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::HighPass {
                    radius: 3.0,
                }))
            }
            "flt-add-noise" => {
                intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::AddNoise {
                    amount: 15.0,
                    gaussian: true,
                    monochromatic: false,
                    seed: 42,
                }))
            }
            "flt-median" => intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::Median {
                radius: 2,
            })),
            "flt-mosaic" => intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::Mosaic {
                cell_size: 8,
            })),
            "flt-vignette" => {
                intents.push(EditorUiIntent::OpenFilterDialog(FilterSpec::Vignette {
                    amount: -35.0,
                    midpoint: 50.0,
                    feather: 50.0,
                }))
            }
            other => {
                if let Some(uid) = other.strip_prefix("plugin-panel:") {
                    intents.push(EditorUiIntent::TogglePluginPanel(uid.to_owned()));
                }
            }
        }
    }

    if !is_open {
        *active_menu = None;
    }
}
