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
use editor_protocol::{EditorCommand, EditorQuickActionConfig, EditorQuickActionId, EditorState};
use egui::{Align, Context, Frame, Layout, Margin, Pos2, Rect, Stroke, Ui, Vec2};

use super::{EditorMenuKind, EditorUiIntent, TOOLBAR_BTN_SIZE, push_semantic};
use crate::ui_prefs::EditorUiPrefs;

const MENU_SPECS: [(EditorMenuKind, &str, &str); 6] = [
    (EditorMenuKind::File, "menu-file", "File"),
    (EditorMenuKind::Edit, "menu-edit", "Edit"),
    (EditorMenuKind::Layer, "menu-layer", "Layer"),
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
        EditorQuickActionId::AddLayer => Icon::Plus,
        EditorQuickActionId::ZoomOut => Icon::ZoomOut,
        EditorQuickActionId::ZoomIn => Icon::ZoomIn,
        EditorQuickActionId::FitView => Icon::FitView,
        EditorQuickActionId::ActualSize => Icon::ActualSize,
        EditorQuickActionId::ToggleRulers => Icon::Ruler,
        EditorQuickActionId::ToggleGuides => Icon::Guides,
        EditorQuickActionId::ToggleGrid => Icon::Grid,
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
        EditorQuickActionId::AddLayer
        | EditorQuickActionId::ZoomOut
        | EditorQuickActionId::ZoomIn
        | EditorQuickActionId::FitView
        | EditorQuickActionId::ActualSize => (false, has_doc),
        EditorQuickActionId::ToggleRulers => (state.show_rulers, true),
        EditorQuickActionId::ToggleGuides => (state.show_guides, true),
        EditorQuickActionId::ToggleGrid => (state.show_grid, true),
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
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_top_bar(
    ctx: &Context,
    ui: &mut Ui,
    state: &EditorState,
    prefs: &mut EditorUiPrefs,
    quick_cfg: &EditorQuickActionConfig,
    is_fullscreen: bool,
    active_menu: &mut Option<EditorMenuKind>,
    menu_anchors: &mut Vec<(EditorMenuKind, Pos2, Rect)>,
    overflow_open: &mut bool,
    overflow_anchor: &mut Option<(Pos2, Rect)>,
    appearance_anchor: &mut Option<(Pos2, Rect)>,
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
                let right_reserve = 96.0;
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
                                    trigger_quick_action(act, &mut intents);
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

                // 3. Right utility buttons: Fullscreen & Appearance/Settings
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

                    let fs_icon = if is_fullscreen {
                        Icon::FullscreenExit
                    } else {
                        Icon::Fullscreen
                    };
                    let fs_resp = toolbar_icon_button(
                        ui,
                        fs_icon,
                        is_fullscreen,
                        true,
                        "Toggle Fullscreen (F11)",
                        TOOLBAR_BTN_SIZE,
                    );
                    if fs_resp.clicked() {
                        intents.push(EditorUiIntent::ToggleFullscreen);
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
            active: prefs.show_layers_panel,
            danger: false,
        }),
        PopupMenuEntry::Item(PopupMenuItem {
            id: "toggle-history",
            label: "History Panel",
            shortcut: "",
            icon: Some(Icon::History),
            enabled: true,
            active: prefs.show_history_panel,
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
                "toggle-layers" => prefs.show_layers_panel,
                "toggle-history" => prefs.show_history_panel,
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
            _ => {}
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

    let entries: Vec<PopupMenuEntry<'_>> = match kind {
        EditorMenuKind::File => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "new-doc",
                label: "New Document…",
                shortcut: "Ctrl+N",
                icon: Some(Icon::NewFile),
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
                label: "Import Image as Layer…",
                shortcut: "",
                icon: Some(Icon::ImageFile),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "save",
                label: "Save…",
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
                id: "copy-layer",
                label: "Copy Layer",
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
                id: "cut-layer",
                label: "Cut Layer",
                shortcut: "Ctrl+X",
                icon: Some(Icon::Crop),
                enabled: has_raster_layer && active_layer.is_some_and(|l| !l.locked),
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
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "settings",
                label: "Settings…",
                shortcut: "Ctrl+,",
                icon: Some(Icon::Settings),
                enabled: true,
                active: false,
                danger: false,
            }),
        ],
        EditorMenuKind::Layer => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "add-layer",
                label: "New Empty Layer",
                shortcut: "Ctrl+Shift+N",
                icon: Some(Icon::Plus),
                enabled: has_doc,
                active: false,
                danger: false,
            }),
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
                id: "toggle-clip",
                label: "Toggle Clipping Mask",
                shortcut: "",
                icon: Some(Icon::Mask),
                enabled: active_layer.is_some(),
                active: active_layer.map(|l| l.clipped_to_below).unwrap_or(false),
                danger: false,
            }),
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item(PopupMenuItem {
                id: "del-layer",
                label: "Delete Layer",
                shortcut: "Del",
                icon: Some(Icon::Trash),
                enabled: doc.map(|d| d.layers.len() > 1).unwrap_or(false),
                active: false,
                danger: true,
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
                icon: Some(Icon::Move),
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
        EditorMenuKind::Window => vec![
            PopupMenuEntry::Item(PopupMenuItem {
                id: "panel-layers",
                label: "Layers Panel",
                shortcut: "",
                icon: Some(Icon::Layers),
                enabled: true,
                active: prefs.show_layers_panel,
                danger: false,
            }),
            PopupMenuEntry::Item(PopupMenuItem {
                id: "panel-history",
                label: "History Panel",
                shortcut: "",
                icon: Some(Icon::History),
                enabled: true,
                active: prefs.show_history_panel,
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
        ],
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
            trailing_check: matches!(kind, EditorMenuKind::View | EditorMenuKind::Window),
            stay_open_ids: &[],
        },
    );

    if let Some(id) = out.clicked_id.as_deref() {
        match id {
            "new-doc" => intents.push(EditorUiIntent::OpenNewDocModal),
            "open-file" => intents.push(EditorUiIntent::OpenFileDialog),
            "import-layer" => intents.push(EditorUiIntent::ImportLayerDialog),
            "save" => intents.push(EditorUiIntent::SaveDialog),
            "save-as" => intents.push(EditorUiIntent::SaveAsDialog),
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
            "settings" => intents.push(EditorUiIntent::OpenSettingsDialog),
            "add-layer" => intents.push(EditorUiIntent::Command(EditorCommand::AddEmptyLayer {
                name: None,
            })),
            "dup-layer" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::DuplicateLayer {
                        layer_id: l.id,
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
            "del-layer" => {
                if let Some(l) = active_layer {
                    intents.push(EditorUiIntent::Command(EditorCommand::DeleteLayer {
                        layer_id: l.id,
                    }));
                }
            }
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
            "panel-layers" => prefs.show_layers_panel = !prefs.show_layers_panel,
            "panel-history" => prefs.show_history_panel = !prefs.show_history_panel,
            "reset-layout" => intents.push(EditorUiIntent::ResetPanelLayout),
            "about" => intents.push(EditorUiIntent::Notice(format!(
                "Photon Editor v{}",
                env!("CARGO_PKG_VERSION")
            ))),
            _ => {}
        }
    }

    if !is_open {
        *active_menu = None;
    }
}
